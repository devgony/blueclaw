/*
 * SPDX-License-Identifier: MIT
 *
 * GATT service for the blueclaw tray app: the selected output, the BLE profile
 * and the highest active layer, which stock ZMK does not report to the host.
 */

#include <errno.h>

#include <zephyr/bluetooth/conn.h>
#include <zephyr/bluetooth/gatt.h>
#include <zephyr/bluetooth/uuid.h>
#include <zephyr/kernel.h>
#include <zephyr/logging/log.h>
#include <zephyr/sys/atomic.h>

#include <zmk/ble.h>
#include <zmk/endpoints.h>
#include <zmk/event_manager.h>
#include <zmk/events/ble_active_profile_changed.h>
#include <zmk/events/endpoint_changed.h>
#include <zmk/events/layer_state_changed.h>
#include <zmk/keymap.h>

LOG_MODULE_DECLARE(zmk, CONFIG_ZMK_LOG_LEVEL);

#define BLUECLAW_UUID(first)                                                                       \
    BT_UUID_DECLARE_128(BT_UUID_128_ENCODE(first, 0x9f2e, 0x4d6b, 0x8c1a, 0x6f3d2e5a7c90))
#define BLUECLAW_UUID_SERVICE BLUECLAW_UUID(0xb1ec1a00)
#define BLUECLAW_UUID_STATE BLUECLAW_UUID(0xb1ec1a01)
#define BLUECLAW_UUID_HOST_PROFILE BLUECLAW_UUID(0xb1ec1a02)

#define STATE_VERSION 1
#define STATE_LEN 4
#define HOST_PROFILE_NONE 0xFF

/* The wire values of the transport byte are ZMK's own enum values. */
BUILD_ASSERT(ZMK_TRANSPORT_NONE == 0 && ZMK_TRANSPORT_USB == 1 && ZMK_TRANSPORT_BLE == 2,
             "blueclaw state format expects none=0, usb=1, ble=2");

static void build_state(uint8_t state[STATE_LEN]) {
    struct zmk_endpoint_instance endpoint = zmk_endpoint_get_selected();

    state[0] = STATE_VERSION;
    state[1] = endpoint.transport;
    state[2] = endpoint.transport == ZMK_TRANSPORT_BLE ? endpoint.ble.profile_index
                                                       : zmk_ble_active_profile_index();
    state[3] = zmk_keymap_highest_layer_active();
}

static ssize_t read_state(struct bt_conn *conn, const struct bt_gatt_attr *attr, void *buf,
                          uint16_t len, uint16_t offset) {
    uint8_t state[STATE_LEN];

    build_state(state);
    return bt_gatt_attr_read(conn, attr, buf, len, offset, state, sizeof(state));
}

static ssize_t read_host_profile(struct bt_conn *conn, const struct bt_gatt_attr *attr, void *buf,
                                 uint16_t len, uint16_t offset) {
    /* Zephyr reads attributes without a connection too, from its GATT shell for one. */
    int index = conn == NULL ? -ENOTCONN : zmk_ble_profile_index(bt_conn_get_dst(conn));
    uint8_t value = index < 0 ? HOST_PROFILE_NONE : index;

    return bt_gatt_attr_read(conn, attr, buf, len, offset, &value, sizeof(value));
}

BT_GATT_SERVICE_DEFINE(
    blueclaw_svc, BT_GATT_PRIMARY_SERVICE(BLUECLAW_UUID_SERVICE),
    BT_GATT_CHARACTERISTIC(BLUECLAW_UUID_STATE, BT_GATT_CHRC_READ | BT_GATT_CHRC_NOTIFY,
                           BT_GATT_PERM_READ_ENCRYPT, read_state, NULL, NULL),
    BT_GATT_CCC(NULL, BT_GATT_PERM_READ_ENCRYPT | BT_GATT_PERM_WRITE_ENCRYPT),
    BT_GATT_CHARACTERISTIC(BLUECLAW_UUID_HOST_PROFILE, BT_GATT_CHRC_READ,
                           BT_GATT_PERM_READ_ENCRYPT, read_host_profile, NULL, NULL));

/* attrs: [0] service, [1] state declaration, [2] state value, [3] state CCC. */
#define STATE_ATTR (&blueclaw_svc.attrs[2])

struct delivery {
    uint8_t state[STATE_LEN];
    /* A subscribed host could not be sent the state. */
    bool failed;
};

/* Signature of a bt_conn_foreach callback; `data` is the delivery in progress. */
static void notify_conn(struct bt_conn *conn, void *data) {
    struct delivery *delivery = data;

    /* A bonded host has its subscription restored as soon as it reconnects, before the link is
     * encrypted. It cannot be sent anything yet, and reads the state once it can. */
    if (bt_conn_get_security(conn) < BT_SECURITY_L2 ||
        !bt_gatt_is_subscribed(conn, STATE_ATTR, BT_GATT_CCC_NOTIFY)) {
        return;
    }

    int err = bt_gatt_notify(conn, STATE_ATTR, delivery->state, STATE_LEN);
    if (err < 0 && err != -ENOTCONN) {
        delivery->failed = true;
    }
}

#define PENDING_LAYER BIT(0)
#define PENDING_ROUTE BIT(1)

/* A host that misses where the keyboard types keeps showing the old answer until the next change,
 * so that notification is tried again for a second. A missed layer is replaced by the next one. */
#define ROUTE_RETRY_DELAY K_MSEC(50)
#define ROUTE_RETRY_LIMIT 20

static atomic_t pending = ATOMIC_INIT(0);

static void notify_work_cb(struct k_work *work);

/* Listeners run on whichever thread raised the event, and Zephyr waits forever for an ATT buffer
 * when a notification is sent from any thread but the system work queue. Sending from there is
 * what makes a notification fail instead of block. ZMK normally raises these events there too, so
 * a burst of them becomes one notification, built after ZMK's own listeners (endpoint selection
 * included) have handled it. */
static K_WORK_DELAYABLE_DEFINE(notify_work, notify_work_cb);

static void notify_work_cb(struct k_work *work) {
    /* Only this handler touches it, and the system work queue runs one handler at a time. */
    static uint8_t route_retries;

    ARG_UNUSED(work);

    atomic_val_t reasons = atomic_clear(&pending);
    struct delivery delivery = {.failed = false};

    build_state(delivery.state);

    if (reasons & PENDING_ROUTE) {
        bt_conn_foreach(BT_CONN_TYPE_LE, notify_conn, &delivery);
        if (delivery.failed && route_retries < ROUTE_RETRY_LIMIT) {
            route_retries++;
            atomic_or(&pending, PENDING_ROUTE);
            k_work_reschedule(&notify_work, ROUTE_RETRY_DELAY);
            return;
        }
        if (delivery.failed) {
            LOG_WRN("blueclaw state notification dropped");
        }
        route_retries = 0;
    } else if ((reasons & PENDING_LAYER) && delivery.state[1] == ZMK_TRANSPORT_BLE) {
        /* Layers go only to the host being typed to: the connection ZMK sends key reports on. */
        struct bt_conn *conn = zmk_ble_active_profile_conn();

        if (conn != NULL) {
            notify_conn(conn, &delivery);
            bt_conn_unref(conn);
        }
    }
}

static int blueclaw_listener(const zmk_event_t *eh) {
    atomic_or(&pending, as_zmk_layer_state_changed(eh) != NULL ? PENDING_LAYER : PENDING_ROUTE);
    k_work_reschedule(&notify_work, K_NO_WAIT);

    return ZMK_EV_EVENT_BUBBLE;
}

ZMK_LISTENER(blueclaw, blueclaw_listener);
ZMK_SUBSCRIPTION(blueclaw, zmk_layer_state_changed);
ZMK_SUBSCRIPTION(blueclaw, zmk_endpoint_changed);
ZMK_SUBSCRIPTION(blueclaw, zmk_ble_active_profile_changed);
