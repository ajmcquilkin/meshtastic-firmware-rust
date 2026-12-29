// SPDX-License-Identifier: MIT OR Apache-2.0
//! micropb-gen driver for stock Meshtastic and `meshrs.v1` protos.
use std::env;
use std::path::{Path, PathBuf};
use std::process;

use micropb_gen::config::{IntSize, OptionalRepr};
use micropb_gen::{Config, Generator};

fn fail(msg: &str) -> ! {
    eprintln!("mesh-pb build.rs: {msg}");
    process::exit(1);
}

fn req_var(key: &str) -> String {
    env::var(key).unwrap_or_else(|_| fail(key))
}

fn req_io<T, E: core::fmt::Display>(result: Result<T, E>, ctx: &str) -> T {
    result.unwrap_or_else(|err| fail(&format!("{ctx}: {err}")))
}

fn req_opt<T>(value: Option<T>, ctx: &str) -> T {
    value.unwrap_or_else(|| fail(ctx))
}

fn main() {
    let manifest = PathBuf::from(req_var("CARGO_MANIFEST_DIR"));
    let proto_root = req_io(
        manifest
            .join("../../third_party/meshtastic-protobufs")
            .canonicalize(),
        "third_party/meshtastic-protobufs",
    );
    let mesh_proto = proto_root.join("meshtastic/mesh.proto");
    let portnums_proto = proto_root.join("meshtastic/portnums.proto");
    let config_proto = proto_root.join("meshtastic/config.proto");
    let admin_proto = proto_root.join("meshtastic/admin.proto");
    let channel_proto = proto_root.join("meshtastic/channel.proto");
    let telemetry_proto = proto_root.join("meshtastic/telemetry.proto");
    let out = PathBuf::from(req_var("OUT_DIR")).join("meshtastic.rs");

    println!("cargo:rerun-if-changed={}", proto_root.display());
    println!("cargo:rerun-if-changed={}", mesh_proto.display());
    println!("cargo:rerun-if-changed={}", portnums_proto.display());
    println!("cargo:rerun-if-changed={}", config_proto.display());
    println!("cargo:rerun-if-changed={}", admin_proto.display());
    println!("cargo:rerun-if-changed={}", channel_proto.display());
    println!("cargo:rerun-if-changed={}", telemetry_proto.display());

    let mut generator = Generator::new();
    generator
        .comments_to_docs(false)
        .calculate_max_size(false)
        .use_container_heapless()
        .configure(".", Config::new().skip(true))
        .configure(
            ".meshtastic.PortNum",
            Config::new().skip(false).enum_unsigned(true),
        )
        .configure(
            ".meshtastic.Data",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.Data.xeddsa_signature",
            Config::new().skip(true),
        )
        .configure(".meshtastic.Data.payload", Config::new().max_bytes(237))
        .configure(
            ".meshtastic.Data.bitfield",
            Config::new().optional_repr(OptionalRepr::Option),
        )
        .configure(
            ".meshtastic.MeshPacket",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.MeshPacket.encrypted",
            Config::new().max_bytes(256),
        )
        .configure(
            ".meshtastic.ToRadio",
            Config::new().skip(false).no_accessors(true),
        )
        .configure_many(
            &[
                ".meshtastic.ToRadio.xmodemPacket",
                ".meshtastic.ToRadio.mqttClientProxyMessage",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.Heartbeat",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.FromRadio",
            Config::new().skip(false).no_accessors(true),
        )
        .configure_many(
            &[
                ".meshtastic.FromRadio.moduleConfig",
                ".meshtastic.FromRadio.queueStatus",
                ".meshtastic.FromRadio.xmodemPacket",
                ".meshtastic.FromRadio.mqttClientProxyMessage",
                ".meshtastic.FromRadio.fileInfo",
                ".meshtastic.FromRadio.clientNotification",
                ".meshtastic.FromRadio.deviceuiConfig",
                ".meshtastic.FromRadio.lockdown_status",
                ".meshtastic.FromRadio.region_presets",
                ".meshtastic.FromRadio.display_frame",
                ".meshtastic.FromRadio.display_palette",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.HardwareModel",
            Config::new().skip(false).enum_unsigned(true),
        )
        .configure(
            ".meshtastic.User",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(".meshtastic.User.id", Config::new().max_bytes(16))
        .configure(".meshtastic.User.long_name", Config::new().max_bytes(24))
        .configure(".meshtastic.User.short_name", Config::new().max_bytes(5))
        .configure(".meshtastic.User.public_key", Config::new().max_bytes(32))
        .configure_many(
            &[
                ".meshtastic.User.macaddr",
                ".meshtastic.User.is_licensed",
                ".meshtastic.User.role",
                ".meshtastic.User.is_unmessagable",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.Routing",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.Routing.Error",
            Config::new().skip(false).enum_unsigned(true),
        )
        .configure_many(
            &[
                ".meshtastic.Routing.route_request",
                ".meshtastic.Routing.route_reply",
                ".meshtastic.Routing.ack_proof",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.NeighborInfo",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.NeighborInfo.neighbors",
            Config::new().max_len(10),
        )
        .configure(
            ".meshtastic.Neighbor",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.RouteDiscovery",
            Config::new().skip(false).no_accessors(true),
        )
        .configure_many(
            &[
                ".meshtastic.RouteDiscovery.route",
                ".meshtastic.RouteDiscovery.route_back",
            ],
            Config::new().max_len(8),
        )
        .configure_many(
            &[
                ".meshtastic.RouteDiscovery.snr_towards",
                ".meshtastic.RouteDiscovery.snr_back",
            ],
            Config::new().max_len(8).int_size(IntSize::S8),
        )
        .configure(
            ".meshtastic.NodeInfo",
            Config::new().skip(false).no_accessors(true),
        )
        .configure_many(
            &[
                ".meshtastic.NodeInfo.position",
                ".meshtastic.NodeInfo.snr",
                ".meshtastic.NodeInfo.last_heard",
                ".meshtastic.NodeInfo.device_metrics",
                ".meshtastic.NodeInfo.channel",
                ".meshtastic.NodeInfo.via_mqtt",
                ".meshtastic.NodeInfo.hops_away",
                ".meshtastic.NodeInfo.is_favorite",
                ".meshtastic.NodeInfo.is_ignored",
                ".meshtastic.NodeInfo.is_key_manually_verified",
                ".meshtastic.NodeInfo.is_muted",
                ".meshtastic.NodeInfo.has_xeddsa_signed",
                ".meshtastic.NodeInfo.heard_on_current_lora",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.DeviceMetadata",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.DeviceMetadata.firmware_version",
            Config::new().max_bytes(16),
        )
        .configure_many(
            &[
                ".meshtastic.DeviceMetadata.device_state_version",
                ".meshtastic.DeviceMetadata.canShutdown",
                ".meshtastic.DeviceMetadata.hasWifi",
                ".meshtastic.DeviceMetadata.hasBluetooth",
                ".meshtastic.DeviceMetadata.hasEthernet",
                ".meshtastic.DeviceMetadata.role",
                ".meshtastic.DeviceMetadata.position_flags",
                ".meshtastic.DeviceMetadata.hasRemoteHardware",
                ".meshtastic.DeviceMetadata.hasPKC",
                ".meshtastic.DeviceMetadata.excluded_modules",
                ".meshtastic.DeviceMetadata.has_xeddsa",
                ".meshtastic.DeviceMetadata.display",
                ".meshtastic.DeviceMetadata.ble_address",
                ".meshtastic.DeviceMetadata.bootloader_version",
                ".meshtastic.DisplayInfo",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.Channel",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.Channel.Role",
            Config::new().skip(false).enum_unsigned(true),
        )
        .configure(
            ".meshtastic.ChannelSettings",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.ChannelSettings.psk",
            Config::new().max_bytes(32),
        )
        .configure(
            ".meshtastic.ChannelSettings.name",
            Config::new().max_bytes(12),
        )
        .configure_many(
            &[
                ".meshtastic.ChannelSettings.channel_num",
                ".meshtastic.ChannelSettings.id",
                ".meshtastic.ChannelSettings.uplink_enabled",
                ".meshtastic.ChannelSettings.downlink_enabled",
                ".meshtastic.ChannelSettings.module_settings",
                ".meshtastic.ChannelSettings.use_aead",
                ".meshtastic.ModuleSettings",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.Position",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.Position.LocSource",
            Config::new().skip(false).enum_unsigned(true),
        )
        .configure_many(
            &[
                ".meshtastic.Position.latitude_i",
                ".meshtastic.Position.longitude_i",
                ".meshtastic.Position.altitude",
            ],
            Config::new().optional_repr(OptionalRepr::Option),
        )
        .configure_many(
            &[
                ".meshtastic.Position.time",
                ".meshtastic.Position.altitude_source",
                ".meshtastic.Position.AltSource",
                ".meshtastic.Position.timestamp",
                ".meshtastic.Position.timestamp_millis_adjust",
                ".meshtastic.Position.altitude_hae",
                ".meshtastic.Position.altitude_geoidal_separation",
                ".meshtastic.Position.PDOP",
                ".meshtastic.Position.HDOP",
                ".meshtastic.Position.VDOP",
                ".meshtastic.Position.gps_accuracy",
                ".meshtastic.Position.ground_speed",
                ".meshtastic.Position.ground_track",
                ".meshtastic.Position.fix_quality",
                ".meshtastic.Position.fix_type",
                ".meshtastic.Position.sats_in_view",
                ".meshtastic.Position.sensor_id",
                ".meshtastic.Position.next_update",
                ".meshtastic.Position.seq_number",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.MyNodeInfo",
            Config::new().skip(false).no_accessors(true),
        )
        .configure_many(
            &[
                ".meshtastic.MyNodeInfo.reboot_count",
                ".meshtastic.MyNodeInfo.min_app_version",
                ".meshtastic.MyNodeInfo.device_id",
                ".meshtastic.MyNodeInfo.pio_env",
                ".meshtastic.MyNodeInfo.firmware_edition",
                ".meshtastic.MyNodeInfo.nodedb_count",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.LogRecord",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.LogRecord.message",
            Config::new().max_bytes(256),
        )
        .configure_many(
            &[
                ".meshtastic.LogRecord.time",
                ".meshtastic.LogRecord.source",
                ".meshtastic.LogRecord.level",
                ".meshtastic.LogRecord.Level",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.Config",
            Config::new().skip(false).no_accessors(true),
        )
        .configure_many(
            &[
                ".meshtastic.Config.device",
                ".meshtastic.Config.position",
                ".meshtastic.Config.power",
                ".meshtastic.Config.network",
                ".meshtastic.Config.display",
                ".meshtastic.Config.bluetooth",
                ".meshtastic.Config.security",
                ".meshtastic.Config.sessionkey",
                ".meshtastic.Config.device_ui",
                ".meshtastic.Config.DeviceConfig",
                ".meshtastic.Config.PositionConfig",
                ".meshtastic.Config.PowerConfig",
                ".meshtastic.Config.NetworkConfig",
                ".meshtastic.Config.DisplayConfig",
                ".meshtastic.Config.BluetoothConfig",
                ".meshtastic.Config.SecurityConfig",
                ".meshtastic.Config.SessionkeyConfig",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.Config.LoRaConfig",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.Config.LoRaConfig.RegionCode",
            Config::new().skip(false).enum_unsigned(true),
        )
        .configure(
            ".meshtastic.Config.LoRaConfig.ModemPreset",
            Config::new().skip(false).enum_unsigned(true),
        )
        .configure_many(
            &[
                ".meshtastic.Config.LoRaConfig.bandwidth",
                ".meshtastic.Config.LoRaConfig.spread_factor",
                ".meshtastic.Config.LoRaConfig.coding_rate",
                ".meshtastic.Config.LoRaConfig.frequency_offset",
                ".meshtastic.Config.LoRaConfig.tx_power",
                ".meshtastic.Config.LoRaConfig.channel_num",
                ".meshtastic.Config.LoRaConfig.override_duty_cycle",
                ".meshtastic.Config.LoRaConfig.sx126x_rx_boosted_gain",
                ".meshtastic.Config.LoRaConfig.override_frequency",
                ".meshtastic.Config.LoRaConfig.pa_fan_disabled",
                ".meshtastic.Config.LoRaConfig.ignore_incoming",
                ".meshtastic.Config.LoRaConfig.ignore_mqtt",
                ".meshtastic.Config.LoRaConfig.config_ok_to_mqtt",
                ".meshtastic.Config.LoRaConfig.fem_lna_mode",
                ".meshtastic.Config.LoRaConfig.serial_hal_only",
                ".meshtastic.Config.LoRaConfig.transparent_mode",
                ".meshtastic.Config.LoRaConfig.FEM_LNA_Mode",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.Telemetry",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.DeviceMetrics",
            Config::new().skip(false).no_accessors(true),
        )
        .configure_many(
            &[
                ".meshtastic.DeviceMetrics.battery_level",
                ".meshtastic.DeviceMetrics.voltage",
                ".meshtastic.DeviceMetrics.channel_utilization",
                ".meshtastic.DeviceMetrics.air_util_tx",
                ".meshtastic.DeviceMetrics.uptime_seconds",
            ],
            Config::new().optional_repr(OptionalRepr::Option),
        )
        .configure_many(
            &[
                ".meshtastic.Telemetry.environment_metrics",
                ".meshtastic.Telemetry.air_quality_metrics",
                ".meshtastic.Telemetry.power_metrics",
                ".meshtastic.Telemetry.local_stats",
                ".meshtastic.Telemetry.health_metrics",
                ".meshtastic.Telemetry.host_metrics",
                ".meshtastic.Telemetry.traffic_management_stats",
                ".meshtastic.Telemetry.soil_water_metrics",
                ".meshtastic.EnvironmentMetrics",
                ".meshtastic.AirQualityMetrics",
                ".meshtastic.PowerMetrics",
                ".meshtastic.LocalStats",
                ".meshtastic.HealthMetrics",
                ".meshtastic.HostMetrics",
                ".meshtastic.TrafficManagementStats",
                ".meshtastic.SoilWaterMetrics",
                ".meshtastic.TelemetrySensorType",
                ".meshtastic.Nau7802Config",
                ".meshtastic.AS3935State",
                ".meshtastic.SEN5XState",
                ".meshtastic.SEN6XState",
            ],
            Config::new().skip(true),
        )
        .configure(
            ".meshtastic.AdminMessage",
            Config::new().skip(false).no_accessors(true),
        )
        .configure(
            ".meshtastic.AdminMessage.ConfigType",
            Config::new().skip(false).enum_unsigned(true),
        )
        .configure(
            ".meshtastic.AdminMessage.session_passkey",
            Config::new().skip(true),
        )
        .configure_many(
            &[
                ".meshtastic.AdminMessage.get_channel_request",
                ".meshtastic.AdminMessage.get_channel_response",
                ".meshtastic.AdminMessage.get_owner_request",
                ".meshtastic.AdminMessage.get_owner_response",
                ".meshtastic.AdminMessage.get_config_response",
                ".meshtastic.AdminMessage.get_module_config_request",
                ".meshtastic.AdminMessage.get_module_config_response",
                ".meshtastic.AdminMessage.get_canned_message_module_messages_request",
                ".meshtastic.AdminMessage.get_canned_message_module_messages_response",
                ".meshtastic.AdminMessage.get_device_metadata_request",
                ".meshtastic.AdminMessage.get_device_metadata_response",
                ".meshtastic.AdminMessage.get_ringtone_request",
                ".meshtastic.AdminMessage.get_ringtone_response",
                ".meshtastic.AdminMessage.get_device_connection_status_request",
                ".meshtastic.AdminMessage.get_device_connection_status_response",
                ".meshtastic.AdminMessage.set_ham_mode",
                ".meshtastic.AdminMessage.get_node_remote_hardware_pins_request",
                ".meshtastic.AdminMessage.get_node_remote_hardware_pins_response",
                ".meshtastic.AdminMessage.enter_dfu_mode_request",
                ".meshtastic.AdminMessage.delete_file_request",
                ".meshtastic.AdminMessage.set_scale",
                ".meshtastic.AdminMessage.backup_preferences",
                ".meshtastic.AdminMessage.restore_preferences",
                ".meshtastic.AdminMessage.remove_backup_preferences",
                ".meshtastic.AdminMessage.send_input_event",
                ".meshtastic.AdminMessage.set_channel",
                ".meshtastic.AdminMessage.set_module_config",
                ".meshtastic.AdminMessage.set_canned_message_module_messages",
                ".meshtastic.AdminMessage.set_ringtone_message",
                ".meshtastic.AdminMessage.remove_by_nodenum",
                ".meshtastic.AdminMessage.set_favorite_node",
                ".meshtastic.AdminMessage.remove_favorite_node",
                ".meshtastic.AdminMessage.get_ui_config_request",
                ".meshtastic.AdminMessage.get_ui_config_response",
                ".meshtastic.AdminMessage.store_ui_config",
                ".meshtastic.AdminMessage.set_ignored_node",
                ".meshtastic.AdminMessage.remove_ignored_node",
                ".meshtastic.AdminMessage.toggle_muted_node",
                ".meshtastic.AdminMessage.get_display_frame_request",
                ".meshtastic.AdminMessage.set_display_mirror",
                ".meshtastic.AdminMessage.begin_edit_settings",
                ".meshtastic.AdminMessage.commit_edit_settings",
                ".meshtastic.AdminMessage.add_contact",
                ".meshtastic.AdminMessage.key_verification",
                ".meshtastic.AdminMessage.factory_reset_device",
                ".meshtastic.AdminMessage.reboot_ota_seconds",
                ".meshtastic.AdminMessage.exit_simulator",
                ".meshtastic.AdminMessage.shutdown_seconds",
                ".meshtastic.AdminMessage.factory_reset_config",
                ".meshtastic.AdminMessage.nodedb_reset",
                ".meshtastic.AdminMessage.ota_request",
                ".meshtastic.AdminMessage.sensor_config",
                ".meshtastic.AdminMessage.lockdown_auth",
                ".meshtastic.AdminMessage.play_ringtone_request",
                ".meshtastic.AdminMessage.ModuleConfigType",
                ".meshtastic.AdminMessage.BackupLocation",
                ".meshtastic.AdminMessage.InputEvent",
                ".meshtastic.AdminMessage.OTAEvent",
            ],
            Config::new().skip(true),
        )
        .configure_many(
            &[
                ".meshtastic.MeshPacket.rx_time",
                ".meshtastic.MeshPacket.priority",
                ".meshtastic.MeshPacket.delayed",
                ".meshtastic.MeshPacket.public_key",
                ".meshtastic.MeshPacket.pki_encrypted",
                ".meshtastic.MeshPacket.tx_after",
                ".meshtastic.MeshPacket.transport_mechanism",
                ".meshtastic.MeshPacket.xeddsa_signed",
                ".meshtastic.MeshPacket.ack_proof_status",
                ".meshtastic.MeshPacket.slot_parity",
                ".meshtastic.MeshPacket.Priority",
                ".meshtastic.MeshPacket.Delayed",
                ".meshtastic.MeshPacket.TransportMechanism",
                ".meshtastic.MeshPacket.AckProofStatus",
                ".meshtastic.MeshPacket.SlotParity",
            ],
            Config::new().skip(true),
        )
        .add_protoc_arg("--include_imports")
        .add_protoc_arg("-I")
        .add_protoc_arg(proto_root.as_os_str())
        .add_protoc_arg("-I")
        .add_protoc_arg("/usr/include");

    req_io(
        generator.compile_protos(
            &[
                portnums_proto,
                mesh_proto,
                config_proto,
                admin_proto,
                channel_proto,
                telemetry_proto,
            ],
            &out,
        ),
        "micropb-gen",
    );

    strip_proto_docs(&out);
    strip_eq_parens(&out);
    reorder_mesh_packet_encode(&out);
    compile_meshrs(&manifest);
}

fn compile_meshrs(manifest: &Path) {
    let proto_root = req_io(
        manifest.join("../../proto/meshrs").canonicalize(),
        "proto/meshrs",
    );
    let proto = proto_root.join("v1.proto");
    let out = PathBuf::from(req_var("OUT_DIR")).join("meshrs.rs");
    println!("cargo:rerun-if-changed={}", proto_root.display());
    println!("cargo:rerun-if-changed={}", proto.display());

    let mut generator = Generator::new();
    generator
        .comments_to_docs(false)
        .calculate_max_size(false)
        .use_container_heapless()
        .configure(".meshrs.v1.Heard.packet", Config::new().max_bytes(512))
        .add_protoc_arg("-I")
        .add_protoc_arg(proto_root.as_os_str())
        .add_protoc_arg("-I")
        .add_protoc_arg("/usr/include");

    req_io(
        generator.compile_protos(&[proto], &out),
        "micropb-gen meshrs",
    );
    strip_proto_docs(&out);
    strip_eq_parens(&out);
}

fn strip_eq_parens(path: &Path) {
    let src = req_io(std::fs::read_to_string(path), &format!("{path:?}"));
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let trimmed = line.trim();
        if let Some(inner) = trimmed
            .strip_prefix("ret &= (")
            .and_then(|rest| rest.strip_suffix(");"))
        {
            let indent_len = line.len().saturating_sub(line.trim_start().len());
            let indent = line.get(..indent_len).unwrap_or("");
            out.push_str(indent);
            out.push_str("ret &= ");
            out.push_str(inner);
            out.push_str(";\n");
        } else {
            out.push_str(line);
            out.push('\n');
        }
    }
    req_io(std::fs::write(path, out), &format!("{path:?}"));
}

fn strip_proto_docs(path: &Path) {
    let src = req_io(std::fs::read_to_string(path), &format!("{path:?}"));
    let mut out = String::with_capacity(src.len());
    for line in src.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("///") || trimmed.starts_with("//!") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    req_io(std::fs::write(path, out), &format!("{path:?}"));
}

fn reorder_mesh_packet_encode(path: &Path) {
    let src = req_io(std::fs::read_to_string(path), &format!("{path:?}"));
    let src = move_oneof_after_channel(&src, "fn encode");
    let src = move_oneof_after_channel(&src, "fn compute_size");
    req_io(std::fs::write(path, src), &format!("{path:?}"));
}

fn move_oneof_after_channel(src: &str, fn_sig: &str) -> String {
    let impl_at = req_opt(
        src.find("impl ::micropb::MessageEncode for MeshPacket"),
        "generated MeshPacket encode impl missing",
    );
    let after_impl = req_opt(src.get(impl_at..), "impl slice");
    let fn_rel = req_opt(
        after_impl.find(fn_sig),
        &format!("generated MeshPacket {fn_sig} missing"),
    );
    let fn_at = impl_at + fn_rel;
    let fn_body = req_opt(
        src.get(fn_at..),
        &format!("generated MeshPacket {fn_sig} slice"),
    );
    let brace_rel = req_opt(
        fn_body.find('{'),
        &format!("generated MeshPacket {fn_sig} opening brace"),
    );
    let body_start = fn_at + brace_rel;
    let body_end = match_brace(src, body_start);
    let body = req_opt(src.get(body_start..=body_end), "fn body");

    let marker = "if let Some(oneof) = &self.r#payload_variant";
    let oneof_rel = req_opt(
        body.find(marker),
        &format!("generated MeshPacket {fn_sig} oneof block missing"),
    );
    let oneof_abs = body_start + oneof_rel;
    let oneof_line_start = src
        .get(..oneof_abs)
        .and_then(|prefix| prefix.rfind('\n'))
        .map(|i| i + 1)
        .unwrap_or(oneof_abs);
    let oneof_brace = src
        .get(oneof_abs..)
        .and_then(|rest| rest.find('{'))
        .map(|rel| rel + oneof_abs)
        .unwrap_or_else(|| fail("oneof brace"));
    let oneof_end = match_brace(src, oneof_brace);
    let oneof_block = req_opt(src.get(oneof_line_start..=oneof_end), "oneof block").to_string();
    let oneof_line_end = src
        .get(oneof_end..)
        .and_then(|rest| rest.find('\n'))
        .map(|i| oneof_end + i + 1)
        .unwrap_or(oneof_end + 1);

    let channel_marker = "let val_ref = &self.r#channel;";
    let ch_rel = req_opt(
        body.find(channel_marker),
        &format!("generated MeshPacket {fn_sig} channel block missing"),
    );
    let ch_abs = body_start + ch_rel;
    let ch_block_start = src
        .get(..ch_abs)
        .and_then(|prefix| prefix.rfind('{'))
        .unwrap_or_else(|| fail("channel block"));
    let ch_block_end = match_brace(src, ch_block_start);
    let insert_at = src
        .get(ch_block_end..)
        .and_then(|rest| rest.find('\n'))
        .map(|i| ch_block_end + i + 1)
        .unwrap_or(ch_block_end + 1);

    if insert_at >= oneof_line_start {
        return src.to_string();
    }

    let mut out = String::with_capacity(src.len());
    out.push_str(req_opt(src.get(..insert_at), "head"));
    out.push_str(&oneof_block);
    if !oneof_block.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(req_opt(src.get(insert_at..oneof_line_start), "mid"));
    out.push_str(req_opt(src.get(oneof_line_end..), "tail"));
    out
}

fn match_brace(src: &str, open: usize) -> usize {
    let bytes = src.as_bytes();
    match bytes.get(open) {
        Some(&b'{') => {}
        _ => fail(&format!("expected '{{' at {open}")),
    }
    let mut depth = 0usize;
    let mut i = open;
    while i < bytes.len() {
        match bytes.get(i) {
            Some(&b'{') => depth += 1,
            Some(&b'}') => {
                depth -= 1;
                if depth == 0 {
                    return i;
                }
            }
            _ => {}
        }
        i += 1;
    }
    fail(&format!("unbalanced brace from {open}"));
}
