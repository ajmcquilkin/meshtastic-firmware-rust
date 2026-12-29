// SPDX-License-Identifier: MIT OR Apache-2.0
use crate::meshrs::meshrs_::v1_ as meshrs;
use crate::meshtastic_ as pb;

pub fn set_user(info: &mut pb::NodeInfo, user: pb::User) {
    info.user = user;
    info._has.set_user();
}

pub fn set_settings(ch: &mut pb::Channel, settings: pb::ChannelSettings) {
    ch.settings = settings;
    ch._has.set_settings();
}

pub fn set_rx_rssi(pkt: &mut pb::MeshPacket, rssi: i32) {
    pkt.rx_rssi = rssi;
    pkt._has.set_rx_rssi();
}

pub fn set_meta(heard: &mut meshrs::Heard, meta: meshrs::RxMeta) {
    heard.meta = meta;
    heard._has.set_meta();
}
