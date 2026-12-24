//! Consultas a PulseAudio (o a PipeWire, que habla el mismo protocolo): qué
//! dispositivos hay y qué apps usan el audio.

use crate::{apps, processes};
use acta_sidecar_kit::platform::AudioProcess;
use acta_sidecar_kit::wire::{AppInfoWire, DeviceWire, DevicesListResult};
use anyhow::{Context, Result};
use pulseaudio::protocol::{
    self, ClientInfoList, Command, CommandReply, Prop, Props, ServerInfo, SinkInfoList, SinkInputInfo, SinkInputInfoList,
    SourceInfo, SourceInfoList, SourceOutputInfoList,
};
use std::collections::{BTreeMap, HashMap};
use std::ffi::{CStr, CString};
use std::io::BufReader;
use std::os::unix::net::UnixStream;
use std::time::Duration;

/// Conexión solo para preguntar. La captura usa el cliente asíncrono de
/// `pulseaudio`, que no ofrece las listas de flujos.
pub struct Query {
    socket: BufReader<UnixStream>,
    version: u16,
    seq: u32,
}

pub fn text(s: &CStr) -> String {
    s.to_string_lossy().into_owned()
}

fn prop(props: &Props, key: Prop) -> Option<String> {
    let bytes = props.get(key)?;
    let value = String::from_utf8_lossy(bytes).trim_end_matches('\0').trim().to_owned();
    (!value.is_empty()).then_some(value)
}

/// Un flujo de audio de una app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppStream {
    pub index: u32,
    pub pid: Option<u32>,
    pub aliases: Vec<String>,
    pub name: String,
    /// Salida por la que suena (solo reproducción).
    pub sink: u32,
}

/// Quién es el dueño de un flujo: sus propiedades y, si faltan, las del cliente.
fn stream(index: u32, sink: u32, props: &Props, client: Option<&Props>) -> AppStream {
    let find = |key: fn() -> Prop| prop(props, key()).or_else(|| client.and_then(|c| prop(c, key())));
    let name = find(|| Prop::ApplicationName).unwrap_or_default();
    let mut aliases: Vec<String> = Vec::new();
    aliases.extend(find(|| Prop::ApplicationProcessBinary));
    aliases.extend(find(|| Prop::ApplicationId));
    // Apps en Flatpak: el PID es el de dentro de su caja, pero el nombre vale.
    for p in [Some(props), client].into_iter().flatten() {
        aliases.extend(
            p.get_bytes(c"pipewire.access.portal.app_id")
                .map(|b| String::from_utf8_lossy(b).trim_end_matches('\0').to_owned())
                .filter(|s| !s.is_empty()),
        );
    }
    AppStream { index, pid: find(|| Prop::ApplicationProcessId).and_then(|p| p.parse().ok()), aliases, name, sink }
}

fn transport(info: &SourceInfoLike<'_>) -> &'static str {
    let (name, bus) = (info.name, info.bus);
    if name.starts_with("bluez") || bus == "bluetooth" {
        "bluetooth"
    } else if bus == "usb" {
        "usb"
    } else if name.starts_with("alsa") {
        "builtin"
    } else {
        "virtual"
    }
}

struct SourceInfoLike<'a> {
    name: &'a str,
    bus: &'a str,
}

fn device(name: &CStr, description: Option<&CString>, props: &Props, default: &str) -> DeviceWire {
    let uid = text(name);
    let bus = prop(props, Prop::DeviceBus).unwrap_or_default();
    DeviceWire {
        name: description.map(|d| text(d)).filter(|d| !d.is_empty()).unwrap_or_else(|| uid.clone()),
        is_default: uid == default,
        transport: transport(&SourceInfoLike { name: &uid, bus: &bus }).into(),
        uid,
    }
}

fn is_microphone(s: &SourceInfo) -> bool {
    s.monitor_of_sink_index.is_none()
}

impl Query {
    pub fn connect() -> Result<Self> {
        let path = pulseaudio::socket_path_from_env().context("no hay servidor de audio (PulseAudio o PipeWire)")?;
        let socket = UnixStream::connect(&path).with_context(|| format!("conectar con {}", path.display()))?;
        socket.set_read_timeout(Some(Duration::from_secs(3)))?;
        socket.set_write_timeout(Some(Duration::from_secs(3)))?;
        let mut q = Self { socket: BufReader::new(socket), version: protocol::MAX_VERSION, seq: 0 };
        let cookie = pulseaudio::cookie_path_from_env().and_then(|p| std::fs::read(p).ok()).unwrap_or_default();
        let auth: protocol::AuthReply = q.ask(&Command::Auth(protocol::AuthParams {
            version: protocol::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie,
        }))?;
        q.version = protocol::MAX_VERSION.min(auth.version);
        let mut props = Props::new();
        props.set(Prop::ApplicationName, c"acta");
        props.set(Prop::ApplicationProcessId, CString::new(std::process::id().to_string())?);
        let _: protocol::SetClientNameReply = q.ask(&Command::SetClientName(props))?;
        Ok(q)
    }

    fn ask<R: CommandReply>(&mut self, command: &Command) -> Result<R> {
        self.seq += 1;
        protocol::write_command_message(self.socket.get_mut(), self.seq, command, self.version)?;
        let (_, reply) = protocol::read_reply_message(&mut self.socket, self.version)?;
        Ok(reply)
    }

    pub fn server(&mut self) -> Result<ServerInfo> {
        self.ask(&Command::GetServerInfo)
    }

    pub fn sources(&mut self) -> Result<Vec<SourceInfo>> {
        self.ask::<SourceInfoList>(&Command::GetSourceInfoList)
    }

    pub fn sinks(&mut self) -> Result<SinkInfoList> {
        self.ask(&Command::GetSinkInfoList)
    }

    fn clients(&mut self) -> Result<HashMap<u32, Props>> {
        Ok(self.ask::<ClientInfoList>(&Command::GetClientInfoList)?.into_iter().map(|c| (c.index, c.props)).collect())
    }

    /// Lo que está sonando, app por app.
    pub fn playing(&mut self) -> Result<Vec<AppStream>> {
        let clients = self.clients()?;
        let inputs: Vec<SinkInputInfo> = self.ask::<SinkInputInfoList>(&Command::GetSinkInputInfoList)?;
        Ok(inputs.iter().map(|i| stream(i.index, i.sink_index, &i.props, i.client_index.and_then(|c| clients.get(&c)))).collect())
    }

    /// Quién está grabando un micrófono ahora mismo.
    pub fn recording(&mut self) -> Result<Vec<AppStream>> {
        let clients = self.clients()?;
        let microphones: Vec<u32> = self.sources()?.iter().filter(|s| is_microphone(s)).map(|s| s.index).collect();
        Ok(self
            .ask::<SourceOutputInfoList>(&Command::GetSourceOutputInfoList)?
            .iter()
            .filter(|o| !o.corked && microphones.contains(&o.source_index))
            .map(|o| stream(o.index, 0, &o.props, o.client_index.and_then(|c| clients.get(&c))))
            .collect())
    }

    pub fn devices(&mut self) -> Result<DevicesListResult> {
        let server = self.server()?;
        let default = |n: &Option<CString>| n.as_ref().map(|n| text(n)).unwrap_or_default();
        let (source, sink) = (default(&server.default_source_name), default(&server.default_sink_name));
        Ok(DevicesListResult {
            inputs: self
                .sources()?
                .iter()
                .filter(|s| is_microphone(s))
                .map(|s| device(&s.name, s.description.as_ref(), &s.props, &source))
                .collect(),
            outputs: self.sinks()?.iter().map(|s| device(&s.name, s.description.as_ref(), &s.props, &sink)).collect(),
        })
    }
}

/// Flujos → apps, con sus procesos auxiliares juntos.
fn group(recording: Vec<AppStream>, playing: Vec<AppStream>, processes: &processes::Processes, me: u32) -> Vec<AudioProcess> {
    let mut out: BTreeMap<String, AudioProcess> = BTreeMap::new();
    for (s, mic) in recording.into_iter().map(|s| (s, true)).chain(playing.into_iter().map(|s| (s, false))) {
        if s.pid == Some(me) {
            continue;
        }
        let root = s.pid.map(|p| processes.root(p));
        let exe = root.and_then(|r| processes.exe(r)).map(str::to_owned);
        let Some(id) = exe.or_else(|| s.aliases.first().cloned()).or_else(|| Some(s.name.clone()).filter(|n| !n.is_empty())) else {
            continue;
        };
        let key = root.map_or_else(|| id.clone(), |r| r.to_string());
        let app = out.entry(key).or_insert_with(|| AudioProcess {
            app: AppInfoWire {
                pid: root.map_or(0, u32::cast_signed),
                name: apps::name_of(&id).unwrap_or_else(|| if s.name.is_empty() { id.clone() } else { s.name.clone() }),
                bundle_id: id,
                audio_pids: vec![],
            },
            aliases: vec![],
            mic_in_use: false,
        });
        app.mic_in_use |= mic;
        if let Some(pid) = s.pid.map(u32::cast_signed)
            && !app.app.audio_pids.contains(&pid)
        {
            app.app.audio_pids.push(pid);
        }
        for alias in s.aliases {
            if !app.aliases.contains(&alias) {
                app.aliases.push(alias);
            }
        }
    }
    out.into_values().collect()
}

pub fn audio_processes() -> Result<Vec<AudioProcess>> {
    let mut q = Query::connect()?;
    Ok(group(q.recording()?, q.playing()?, &processes::snapshot(), std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn props(pairs: &[(Prop, &str)]) -> Props {
        let mut p = Props::new();
        for (k, v) in pairs {
            p.set(*k, CString::new(*v).unwrap_or_default());
        }
        p
    }

    #[test]
    fn a_stream_without_owner_takes_it_from_its_client() {
        let own = props(&[(Prop::MediaName, "Playback")]);
        let client = props(&[
            (Prop::ApplicationName, "Google Chrome"),
            (Prop::ApplicationProcessId, "21"),
            (Prop::ApplicationProcessBinary, "chrome"),
        ]);
        let s = stream(5, 1, &own, Some(&client));
        assert_eq!((s.pid, s.name.as_str(), s.aliases), (Some(21), "Google Chrome", vec!["chrome".to_owned()]));
        assert_eq!(stream(5, 1, &own, None).pid, None);
    }

    #[test]
    fn helpers_are_grouped_and_acta_is_ignored() {
        let p = |pid, parent, exe: &str| (pid, (parent, exe.to_owned()));
        let tree = processes::Processes(HashMap::from([p(20, 1, "chrome"), p(21, 20, "chrome"), p(22, 20, "chrome"), p(9, 1, "acta-linux")]));
        let s = |pid| AppStream { index: pid, pid: Some(pid), aliases: vec!["chrome".into()], name: "Chrome".into(), sink: 0 };
        let apps = group(vec![s(21), s(9)], vec![s(22)], &tree, 9);
        assert_eq!(apps.len(), 1);
        assert_eq!((apps[0].app.pid, apps[0].mic_in_use), (20, true));
        assert_eq!(apps[0].app.audio_pids, [21, 22]);
    }

    #[test]
    fn the_kind_of_device_comes_from_its_name_and_bus() {
        let t = |name, bus| transport(&SourceInfoLike { name, bus });
        assert_eq!(t("alsa_input.usb-Blue_Yeti", "usb"), "usb");
        assert_eq!(t("bluez_input.00_11", ""), "bluetooth");
        assert_eq!(t("alsa_input.pci-0000", "pci"), "builtin");
        assert_eq!(t("virtual_mic", ""), "virtual");
    }
}
