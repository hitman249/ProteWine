/*
 * Динамический мост к xdg-desktop-portal ScreenCast через libdbus-1.so.3.
 *
 * libdbus не линкуется в бинарь: библиотека ищется через dlopen при старте
 * стриминга. Заголовки dbus используются только на этапе компиляции.
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <sys/time.h>
#include <time.h>
#include <dbus/dbus.h>

typedef struct PwsPortal {
    DBusConnection *conn;
    char session_handle[512];
    uint32_t node_id;
    int remote_fd;
    char restore_token[512];
    char error[256];
} PwsPortal;

typedef struct DbusApi {
    void *lib;
    DBusConnection *(*bus_get_private)(DBusBusType type, DBusError *error);
    dbus_bool_t (*bus_add_match)(DBusConnection *connection, const char *rule, DBusError *error);
    const char *(*bus_get_unique_name)(DBusConnection *connection);
    void (*connection_set_exit_on_disconnect)(DBusConnection *connection, dbus_bool_t exit);
    dbus_bool_t (*connection_read_write_dispatch)(DBusConnection *connection, int timeout_milliseconds);
    DBusMessage *(*connection_pop_message)(DBusConnection *connection);
    void (*connection_close)(DBusConnection *connection);
    void (*connection_unref)(DBusConnection *connection);
    DBusMessage *(*message_new_method_call)(const char *bus_name, const char *path,
                                            const char *iface, const char *method);
    void (*message_unref)(DBusMessage *message);
    dbus_bool_t (*message_is_signal)(DBusMessage *message, const char *iface, const char *member);
    const char *(*message_get_path)(DBusMessage *message);
    void (*message_iter_init_append)(DBusMessage *message, DBusMessageIter *iter);
    dbus_bool_t (*message_iter_append_basic)(DBusMessageIter *iter, int type, const void *value);
    dbus_bool_t (*message_iter_open_container)(DBusMessageIter *iter, int type,
                                               const char *contained_signature, DBusMessageIter *sub);
    dbus_bool_t (*message_iter_close_container)(DBusMessageIter *iter, DBusMessageIter *sub);
    dbus_bool_t (*message_iter_init)(DBusMessage *message, DBusMessageIter *iter);
    int (*message_iter_get_arg_type)(DBusMessageIter *iter);
    void (*message_iter_recurse)(DBusMessageIter *iter, DBusMessageIter *sub);
    void (*message_iter_get_basic)(DBusMessageIter *iter, void *value);
    dbus_bool_t (*message_iter_next)(DBusMessageIter *iter);
    DBusMessage *(*connection_send_with_reply_and_block)(DBusConnection *connection, DBusMessage *message,
                                                         int timeout_milliseconds, DBusError *error);
    void (*error_init)(DBusError *error);
    void (*error_free)(DBusError *error);
    dbus_bool_t (*error_is_set)(const DBusError *error);
} DbusApi;

static DbusApi g_dbus;
static int g_dbus_loaded = 0;

#define LOAD_DBUS_SYMBOL(api, field, name) \
    do { \
        *(void **)(&(api)->field) = dlsym((api)->lib, name); \
        if (!(api)->field) { \
            fprintf(stderr, "[portal] symbol %s not found\n", name); \
            return -1; \
        } \
    } while (0)

static int dbus_api_ensure(void) {
    if (g_dbus_loaded) return g_dbus.lib ? 0 : -1;
    g_dbus_loaded = 1;
    memset(&g_dbus, 0, sizeof(g_dbus));
    g_dbus.lib = dlopen("libdbus-1.so.3", RTLD_LAZY | RTLD_LOCAL);
    if (!g_dbus.lib) g_dbus.lib = dlopen("libdbus-1.so", RTLD_LAZY | RTLD_LOCAL);
    if (!g_dbus.lib) return -1;
    LOAD_DBUS_SYMBOL(&g_dbus, bus_get_private, "dbus_bus_get_private");
    LOAD_DBUS_SYMBOL(&g_dbus, bus_add_match, "dbus_bus_add_match");
    LOAD_DBUS_SYMBOL(&g_dbus, bus_get_unique_name, "dbus_bus_get_unique_name");
    LOAD_DBUS_SYMBOL(&g_dbus, connection_set_exit_on_disconnect, "dbus_connection_set_exit_on_disconnect");
    LOAD_DBUS_SYMBOL(&g_dbus, connection_read_write_dispatch, "dbus_connection_read_write_dispatch");
    LOAD_DBUS_SYMBOL(&g_dbus, connection_pop_message, "dbus_connection_pop_message");
    LOAD_DBUS_SYMBOL(&g_dbus, connection_close, "dbus_connection_close");
    LOAD_DBUS_SYMBOL(&g_dbus, connection_unref, "dbus_connection_unref");
    LOAD_DBUS_SYMBOL(&g_dbus, message_new_method_call, "dbus_message_new_method_call");
    LOAD_DBUS_SYMBOL(&g_dbus, message_unref, "dbus_message_unref");
    LOAD_DBUS_SYMBOL(&g_dbus, message_is_signal, "dbus_message_is_signal");
    LOAD_DBUS_SYMBOL(&g_dbus, message_get_path, "dbus_message_get_path");
    LOAD_DBUS_SYMBOL(&g_dbus, message_iter_init_append, "dbus_message_iter_init_append");
    LOAD_DBUS_SYMBOL(&g_dbus, message_iter_append_basic, "dbus_message_iter_append_basic");
    LOAD_DBUS_SYMBOL(&g_dbus, message_iter_open_container, "dbus_message_iter_open_container");
    LOAD_DBUS_SYMBOL(&g_dbus, message_iter_close_container, "dbus_message_iter_close_container");
    LOAD_DBUS_SYMBOL(&g_dbus, message_iter_init, "dbus_message_iter_init");
    LOAD_DBUS_SYMBOL(&g_dbus, message_iter_get_arg_type, "dbus_message_iter_get_arg_type");
    LOAD_DBUS_SYMBOL(&g_dbus, message_iter_recurse, "dbus_message_iter_recurse");
    LOAD_DBUS_SYMBOL(&g_dbus, message_iter_get_basic, "dbus_message_iter_get_basic");
    LOAD_DBUS_SYMBOL(&g_dbus, message_iter_next, "dbus_message_iter_next");
    LOAD_DBUS_SYMBOL(&g_dbus, connection_send_with_reply_and_block, "dbus_connection_send_with_reply_and_block");
    LOAD_DBUS_SYMBOL(&g_dbus, error_init, "dbus_error_init");
    LOAD_DBUS_SYMBOL(&g_dbus, error_free, "dbus_error_free");
    LOAD_DBUS_SYMBOL(&g_dbus, error_is_set, "dbus_error_is_set");
    return 0;
}

static void set_error(PwsPortal *portal, const char *fmt, ...) {
    if (!portal) return;
    va_list args;
    va_start(args, fmt);
    vsnprintf(portal->error, sizeof(portal->error), fmt, args);
    va_end(args);
}

static void free_error(DBusError *error) {
    if (g_dbus.error_is_set(error)) {
        g_dbus.error_free(error);
    }
}

static const char *error_detail(DBusError *error, const char *fallback) {
    return g_dbus.error_is_set(error) ? error->message : fallback;
}

static int append_dict_string(DBusMessageIter *dict, const char *key, const char *value) {
    DBusMessageIter entry, variant;
    if (!g_dbus.message_iter_open_container(dict, DBUS_TYPE_DICT_ENTRY, NULL, &entry)) return -1;
    if (!g_dbus.message_iter_append_basic(&entry, DBUS_TYPE_STRING, &key)) return -1;
    if (!g_dbus.message_iter_open_container(&entry, DBUS_TYPE_VARIANT, "s", &variant)) return -1;
    if (!g_dbus.message_iter_append_basic(&variant, DBUS_TYPE_STRING, &value)) return -1;
    if (!g_dbus.message_iter_close_container(&entry, &variant)) return -1;
    if (!g_dbus.message_iter_close_container(dict, &entry)) return -1;
    return 0;
}

static int append_dict_uint(DBusMessageIter *dict, const char *key, uint32_t value) {
    DBusMessageIter entry, variant;
    if (!g_dbus.message_iter_open_container(dict, DBUS_TYPE_DICT_ENTRY, NULL, &entry)) return -1;
    if (!g_dbus.message_iter_append_basic(&entry, DBUS_TYPE_STRING, &key)) return -1;
    if (!g_dbus.message_iter_open_container(&entry, DBUS_TYPE_VARIANT, "u", &variant)) return -1;
    if (!g_dbus.message_iter_append_basic(&variant, DBUS_TYPE_UINT32, &value)) return -1;
    if (!g_dbus.message_iter_close_container(&entry, &variant)) return -1;
    if (!g_dbus.message_iter_close_container(dict, &entry)) return -1;
    return 0;
}

static int append_dict_bool(DBusMessageIter *dict, const char *key, int value) {
    DBusMessageIter entry, variant;
    dbus_bool_t flag = value ? TRUE : FALSE;
    if (!g_dbus.message_iter_open_container(dict, DBUS_TYPE_DICT_ENTRY, NULL, &entry)) return -1;
    if (!g_dbus.message_iter_append_basic(&entry, DBUS_TYPE_STRING, &key)) return -1;
    if (!g_dbus.message_iter_open_container(&entry, DBUS_TYPE_VARIANT, "b", &variant)) return -1;
    if (!g_dbus.message_iter_append_basic(&variant, DBUS_TYPE_BOOLEAN, &flag)) return -1;
    if (!g_dbus.message_iter_close_container(&entry, &variant)) return -1;
    if (!g_dbus.message_iter_close_container(dict, &entry)) return -1;
    return 0;
}

static int parse_results_variant(DBusMessageIter *dict, PwsPortal *portal, int want_streams) {
    DBusMessageIter entry;
    if (g_dbus.message_iter_get_arg_type(dict) != DBUS_TYPE_ARRAY) return -1;
    g_dbus.message_iter_recurse(dict, &entry);
    while (g_dbus.message_iter_get_arg_type(&entry) == DBUS_TYPE_DICT_ENTRY) {
        DBusMessageIter fields, value_variant, value_iter;
        g_dbus.message_iter_recurse(&entry, &fields);
        if (g_dbus.message_iter_get_arg_type(&fields) == DBUS_TYPE_STRING) {
            const char *key = NULL;
            g_dbus.message_iter_get_basic(&fields, &key);
            g_dbus.message_iter_next(&fields);
            if (key && g_dbus.message_iter_get_arg_type(&fields) == DBUS_TYPE_VARIANT) {
                g_dbus.message_iter_recurse(&fields, &value_variant);
                value_iter = value_variant;
                int type = g_dbus.message_iter_get_arg_type(&value_iter);
                if (strcmp(key, "session_handle") == 0 &&
                    (type == DBUS_TYPE_STRING || type == DBUS_TYPE_OBJECT_PATH)) {
                    const char *value = NULL;
                    g_dbus.message_iter_get_basic(&value_iter, &value);
                    if (value) snprintf(portal->session_handle, sizeof(portal->session_handle), "%s", value);
                } else if (strcmp(key, "restore_token") == 0 && type == DBUS_TYPE_STRING) {
                    const char *value = NULL;
                    g_dbus.message_iter_get_basic(&value_iter, &value);
                    if (value) snprintf(portal->restore_token, sizeof(portal->restore_token), "%s", value);
                } else if (strcmp(key, "streams") == 0 && want_streams) {
                    DBusMessageIter array_iter, struct_iter;
                    g_dbus.message_iter_recurse(&value_iter, &array_iter);
                    if (g_dbus.message_iter_get_arg_type(&array_iter) == DBUS_TYPE_STRUCT) {
                        g_dbus.message_iter_recurse(&array_iter, &struct_iter);
                        if (g_dbus.message_iter_get_arg_type(&struct_iter) == DBUS_TYPE_UINT32) {
                            uint32_t node = 0;
                            g_dbus.message_iter_get_basic(&struct_iter, &node);
                            portal->node_id = node;
                        }
                    }
                }
            }
        }
        if (!g_dbus.message_iter_next(&entry)) break;
    }
    return want_streams ? (portal->node_id > 0 ? 0 : -1) : 0;
}

static int portal_request(PwsPortal *portal, const char *interface, const char *method,
                          const char *handle, uint32_t source_type, int want_streams) {
    DBusError error;
    g_dbus.error_init(&error);
    DBusMessage *message = g_dbus.message_new_method_call(
        "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop",
        interface, method);
    if (!message) {
        set_error(portal, "portal %s: failed to create DBusMessage", method);
        return -1;
    }
    DBusMessageIter iter, options;
    g_dbus.message_iter_init_append(message, &iter);

    char token[96];
    static unsigned long counter = 0;
    snprintf(token, sizeof(token), "protewine%ld_%ld", (long)getpid(), (long)(++counter));
    int needs_handle = strcmp(method, "CreateSession") != 0;
    if (needs_handle) {
        const char *h = handle;
        g_dbus.message_iter_append_basic(&iter, DBUS_TYPE_OBJECT_PATH, &h);
    }
    if (strcmp(method, "Start") == 0) {
        const char *parent = "";
        g_dbus.message_iter_append_basic(&iter, DBUS_TYPE_STRING, &parent);
    }
    if (!g_dbus.message_iter_open_container(&iter, DBUS_TYPE_ARRAY, "{sv}", &options)) {
        g_dbus.message_unref(message);
        set_error(portal, "portal %s: failed to build options", method);
        return -1;
    }
    if (strcmp(method, "CreateSession") == 0) {
        char session_token[96];
        snprintf(session_token, sizeof(session_token), "protewine_ss_%ld_%ld",
                 (long)getpid(), (long)time(NULL));
        append_dict_string(&options, "handle_token", token);
        append_dict_string(&options, "session_handle_token", session_token);
    } else if (strcmp(method, "SelectSources") == 0) {
        append_dict_string(&options, "handle_token", token);
        append_dict_uint(&options, "types", source_type ? source_type : 1u);
        append_dict_bool(&options, "multiple", 0);
        append_dict_uint(&options, "cursor_mode", 1);
    } else if (strcmp(method, "Start") == 0) {
        append_dict_string(&options, "handle_token", token);
    }
    g_dbus.message_iter_close_container(&iter, &options);

    DBusMessage *reply = g_dbus.connection_send_with_reply_and_block(portal->conn, message, 25000, &error);
    g_dbus.message_unref(message);
    if (!reply) {
        set_error(portal, "portal %s: %s", method, error_detail(&error, "no D-Bus reply"));
        free_error(&error);
        return -1;
    }
    if (strcmp(method, "OpenPipeWireRemote") == 0) {
        DBusMessageIter reply_iter;
        if (!g_dbus.message_iter_init(reply, &reply_iter) ||
            g_dbus.message_iter_get_arg_type(&reply_iter) != DBUS_TYPE_UNIX_FD) {
            set_error(portal, "portal OpenPipeWireRemote: no unix fd in reply");
            g_dbus.message_unref(reply);
            return -1;
        }
        int fd = -1;
        g_dbus.message_iter_get_basic(&reply_iter, &fd);
        if (fd >= 0) fd = dup(fd);
        g_dbus.message_unref(reply);
        portal->remote_fd = fd;
        return fd >= 0 ? 0 : -1;
    }

    char request_path[512] = {0};
    DBusMessageIter reply_iter;
    if (g_dbus.message_iter_init(reply, &reply_iter) &&
        g_dbus.message_iter_get_arg_type(&reply_iter) == DBUS_TYPE_OBJECT_PATH) {
        const char *path = NULL;
        g_dbus.message_iter_get_basic(&reply_iter, &path);
        if (path) snprintf(request_path, sizeof(request_path), "%s", path);
    }
    g_dbus.message_unref(reply);
    if (request_path[0] == '\0') {
        const char *unique = g_dbus.bus_get_unique_name(portal->conn);
        char sender[128] = "0";
        if (unique) {
            while (*unique == '.' || *unique == ':') unique++;
            snprintf(sender, sizeof(sender), "%s", unique);
        }
        snprintf(request_path, sizeof(request_path),
                 "/org/freedesktop/portal/desktop/request/%s/%s", sender, token);
    }

    struct timeval started;
    gettimeofday(&started, NULL);
    for (;;) {
        struct timeval now;
        gettimeofday(&now, NULL);
        long elapsed_ms = (now.tv_sec - started.tv_sec) * 1000L +
                          (now.tv_usec - started.tv_usec) / 1000L;
        if (elapsed_ms > 25000) {
            set_error(portal, "portal %s: reply timeout", method);
            return -1;
        }
        g_dbus.connection_read_write_dispatch(portal->conn, 50);
        DBusMessage *signal_msg;
        while ((signal_msg = g_dbus.connection_pop_message(portal->conn)) != NULL) {
            int is_response = g_dbus.message_is_signal(signal_msg, "org.freedesktop.portal.Request", "Response");
            const char *path = g_dbus.message_get_path(signal_msg);
            if (is_response && path && strcmp(path, request_path) == 0) {
                DBusMessageIter sig_iter;
                if (!g_dbus.message_iter_init(signal_msg, &sig_iter) ||
                    g_dbus.message_iter_get_arg_type(&sig_iter) != DBUS_TYPE_UINT32) {
                    set_error(portal, "portal %s: invalid Response", method);
                    g_dbus.message_unref(signal_msg);
                    return -1;
                }
                uint32_t response = 1;
                g_dbus.message_iter_get_basic(&sig_iter, &response);
                if (response != 0) {
                    set_error(portal, "portal %s: %s", method,
                              response == 1 ? "canceled by user" : "portal refusal");
                    g_dbus.message_unref(signal_msg);
                    return -1;
                }
                if (g_dbus.message_iter_next(&sig_iter) &&
                    g_dbus.message_iter_get_arg_type(&sig_iter) == DBUS_TYPE_ARRAY) {
                    if (parse_results_variant(&sig_iter, portal, want_streams) != 0) {
                        set_error(portal, "portal %s: no stream node in reply", method);
                        g_dbus.message_unref(signal_msg);
                        return -1;
                    }
                } else if (want_streams) {
                    set_error(portal, "portal %s: no results in reply", method);
                    g_dbus.message_unref(signal_msg);
                    return -1;
                }
                g_dbus.message_unref(signal_msg);
                return 0;
            }
            g_dbus.message_unref(signal_msg);
        }
    }
}

PwsPortal *pws_portal_open_screencast(int prefer_window) {
    if (dbus_api_ensure() != 0) {
        return NULL;
    }
    PwsPortal *portal = calloc(1, sizeof(PwsPortal));
    if (!portal) return NULL;
    portal->remote_fd = -1;
    DBusError error;
    g_dbus.error_init(&error);
    portal->conn = g_dbus.bus_get_private(DBUS_BUS_SESSION, &error);
    if (!portal->conn) {
        set_error(portal, "portal D-Bus: %s", error_detail(&error, "no D-Bus session"));
        free_error(&error);
        return portal;
    }
    free_error(&error);
    g_dbus.connection_set_exit_on_disconnect(portal->conn, FALSE);
    g_dbus.error_init(&error);
    g_dbus.bus_add_match(portal->conn,
        "type='signal',interface='org.freedesktop.portal.Request',member='Response'", &error);
    free_error(&error);

    if (portal_request(portal, "org.freedesktop.portal.ScreenCast", "CreateSession",
                       NULL, 0, 0) != 0 || portal->session_handle[0] == '\0') {
        if (portal->error[0] == '\0') set_error(portal, "portal CreateSession: missing session_handle");
        return portal;
    }
    if (portal_request(portal, "org.freedesktop.portal.ScreenCast", "SelectSources",
                       portal->session_handle, prefer_window ? 2u : 1u, 0) != 0) {
        return portal;
    }
    if (portal_request(portal, "org.freedesktop.portal.ScreenCast", "Start",
                       portal->session_handle, 0, 1) != 0) {
        return portal;
    }
    if (portal_request(portal, "org.freedesktop.portal.ScreenCast", "OpenPipeWireRemote",
                       portal->session_handle, 0, 0) != 0) {
        return portal;
    }
    return portal;
}

void pws_portal_free(PwsPortal *portal) {
    if (!portal) return;
    if (portal->conn) {
        g_dbus.connection_close(portal->conn);
        g_dbus.connection_unref(portal->conn);
        portal->conn = NULL;
    }
    if (portal->remote_fd >= 0) {
        close(portal->remote_fd);
        portal->remote_fd = -1;
    }
    free(portal);
}

int pws_portal_take_fd(PwsPortal *portal) {
    if (!portal) return -1;
    int fd = portal->remote_fd;
    portal->remote_fd = -1;
    return fd;
}

uint32_t pws_portal_node_id(const PwsPortal *portal) {
    return portal ? portal->node_id : 0;
}

const char *pws_portal_restore_token(const PwsPortal *portal) {
    return portal ? portal->restore_token : "";
}

const char *pws_portal_error(const PwsPortal *portal) {
    return portal ? portal->error : "libdbus-1 or portal unavailable";
}
