// SPDX-License-Identifier: MIT OR Apache-2.0
use std::env;
use std::path::{Path, PathBuf};
use std::process;

use micropb_gen::config::OptionalRepr;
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
    let out = PathBuf::from(req_var("OUT_DIR")).join("meshtastic.rs");

    println!("cargo:rerun-if-changed={}", proto_root.display());
    println!("cargo:rerun-if-changed={}", mesh_proto.display());
    println!("cargo:rerun-if-changed={}", portnums_proto.display());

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
        .configure_many(
            &[
                ".meshtastic.MeshPacket.decoded",
                ".meshtastic.MeshPacket.rx_time",
                ".meshtastic.MeshPacket.rx_snr",
                ".meshtastic.MeshPacket.priority",
                ".meshtastic.MeshPacket.rx_rssi",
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
        generator.compile_protos(&[portnums_proto, mesh_proto], &out),
        "micropb-gen",
    );

    strip_proto_docs(&out);
    reorder_mesh_packet_encode(&out);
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
