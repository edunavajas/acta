"""Escritorio de mentira para el portal ScreenCast: acepta siempre y comparte el
nodo de PipeWire que se le indica. Uso: portal.py <id del nodo>"""
import sys

import dbus
import dbus.mainloop.glib
import dbus.service
from gi.repository import GLib

IFACE = "org.freedesktop.impl.portal.ScreenCast"
NODE = int(sys.argv[1])
OK = dbus.UInt32(0)
PROPERTIES = {"AvailableSourceTypes": dbus.UInt32(3), "AvailableCursorModes": dbus.UInt32(7), "version": dbus.UInt32(5)}


def options(**values):
    return dbus.Dictionary(values, signature="sv")


class Session(dbus.service.Object):
    @dbus.service.method("org.freedesktop.impl.portal.Session")
    def Close(self):
        self.remove_from_connection()


class Desktop(dbus.service.Object):
    @dbus.service.method(IFACE, in_signature="oosa{sv}", out_signature="ua{sv}")
    def CreateSession(self, handle, session, app, opts):
        Session(self.connection, session)
        return OK, options(session_id="prueba")

    @dbus.service.method(IFACE, in_signature="oosa{sv}", out_signature="ua{sv}")
    def SelectSources(self, handle, session, app, opts):
        print("SelectSources", {str(k): str(v) for k, v in opts.items()}, flush=True)
        return OK, options()

    @dbus.service.method(IFACE, in_signature="oossa{sv}", out_signature="ua{sv}")
    def Start(self, handle, session, app, window, opts):
        size = dbus.Struct((dbus.Int32(1280), dbus.Int32(720)))
        stream = dbus.Struct((dbus.UInt32(NODE), options(size=size, source_type=dbus.UInt32(1))))
        remember = dbus.Struct(("prueba", dbus.UInt32(1), dbus.String("pantalla", variant_level=1)), signature="suv")
        return OK, options(streams=dbus.Array([stream], signature="(ua{sv})"), persist_mode=dbus.UInt32(2), restore_data=remember)

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="ss", out_signature="v")
    def Get(self, iface, name):
        return PROPERTIES[name]

    @dbus.service.method(dbus.PROPERTIES_IFACE, in_signature="s", out_signature="a{sv}")
    def GetAll(self, iface):
        return PROPERTIES if iface == IFACE else {}


dbus.mainloop.glib.DBusGMainLoop(set_as_default=True)
bus = dbus.SessionBus()
name = dbus.service.BusName("org.freedesktop.impl.portal.desktop.prueba", bus)
desktop = Desktop(bus, "/org/freedesktop/portal/desktop")
GLib.MainLoop().run()
