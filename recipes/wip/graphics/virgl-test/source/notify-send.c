/* Minimal notify-send: notify-send SUMMARY [BODY] [TIMEOUT_MS]
 * Calls org.freedesktop.Notifications.Notify on the session bus (libdbus). */
#include <dbus/dbus.h>
#include <stdio.h>
#include <stdlib.h>

int main(int argc, char **argv) {
    if (argc < 2) {
        fprintf(stderr, "usage: %s SUMMARY [BODY] [TIMEOUT_MS]\n", argv[0]);
        return 2;
    }
    const char *app = "notify-send", *icon = "", *summary = argv[1];
    const char *body = argc > 2 ? argv[2] : "";
    dbus_int32_t timeout = argc > 3 ? atoi(argv[3]) : -1;
    dbus_uint32_t replaces = 0;

    DBusError err;
    dbus_error_init(&err);
    DBusConnection *conn = dbus_bus_get(DBUS_BUS_SESSION, &err);
    if (!conn) {
        fprintf(stderr, "session bus: %s\n", err.message);
        return 1;
    }
    DBusMessage *msg = dbus_message_new_method_call(
        "org.freedesktop.Notifications", "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications", "Notify");
    DBusMessageIter it, sub;
    dbus_message_iter_init_append(msg, &it);
    dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &app);
    dbus_message_iter_append_basic(&it, DBUS_TYPE_UINT32, &replaces);
    dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &icon);
    dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &summary);
    dbus_message_iter_append_basic(&it, DBUS_TYPE_STRING, &body);
    dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "s", &sub);
    dbus_message_iter_close_container(&it, &sub);
    dbus_message_iter_open_container(&it, DBUS_TYPE_ARRAY, "{sv}", &sub);
    dbus_message_iter_close_container(&it, &sub);
    dbus_message_iter_append_basic(&it, DBUS_TYPE_INT32, &timeout);

    DBusMessage *reply = dbus_connection_send_with_reply_and_block(conn, msg, 10000, &err);
    if (!reply) {
        fprintf(stderr, "Notify: %s\n", err.message);
        return 1;
    }
    dbus_uint32_t id = 0;
    dbus_message_get_args(reply, &err, DBUS_TYPE_UINT32, &id, DBUS_TYPE_INVALID);
    printf("notification id %u\n", id);
    return 0;
}
