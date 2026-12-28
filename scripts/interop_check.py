#!/usr/bin/env python3
"""TCP client + UDP sniffer for meshtasticd <-> mesh-host interop."""

from __future__ import annotations

import argparse
import socket
import struct
import sys
import threading
import time


def join_groups(groups: list[str], port: int) -> socket.socket:
    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM, socket.IPPROTO_UDP)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    if hasattr(socket, "SO_REUSEPORT"):
        sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEPORT, 1)
    sock.bind(("0.0.0.0", port))
    for group in groups:
        mreq = struct.pack("=4s4s", socket.inet_aton(group), socket.inet_aton("0.0.0.0"))
        sock.setsockopt(socket.IPPROTO_IP, socket.IP_ADD_MEMBERSHIP, mreq)
    sock.settimeout(0.5)
    return sock


def sniff(sock: socket.socket, packets: list[bytes], stop: threading.Event) -> None:
    while not stop.is_set():
        try:
            data, _addr = sock.recvfrom(2048)
        except socket.timeout:
            continue
        except OSError:
            return
        if data:
            packets.append(data)


def node_num(value: object) -> int | None:
    if isinstance(value, bool):
        return None
    if isinstance(value, int):
        return value
    if isinstance(value, str):
        text = value.strip()
        if text.startswith("!"):
            try:
                return int(text[1:], 16)
            except ValueError:
                return None
        try:
            return int(text, 0)
        except ValueError:
            return None
    return None


TEXT_PORTS = {1, "TEXT_MESSAGE_APP", "TEXT_MESSAGE"}


def packet_text(packet: dict) -> tuple[int | None, str | None]:
    decoded = packet.get("decoded") or {}
    port = decoded.get("portnum")
    from_num = node_num(packet.get("from"))
    if from_num is None:
        from_num = node_num(packet.get("fromId"))
    if port not in TEXT_PORTS:
        return from_num, None
    text = decoded.get("text")
    if not text:
        payload = decoded.get("payload")
        if isinstance(payload, (bytes, bytearray)):
            try:
                text = payload.decode("utf-8")
            except UnicodeDecodeError:
                text = None
        elif isinstance(payload, str):
            text = payload
    return from_num, text


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--msg-host", required=True)
    parser.add_argument("--msg-d", required=True)
    parser.add_argument("--capture", required=True)
    parser.add_argument("--timeout", type=float, default=90)
    parser.add_argument(
        "--group",
        action="append",
        dest="groups",
        default=None,
        help="multicast group (repeatable; default 224.0.0.69 and 239.0.0.69)",
    )
    parser.add_argument("--port", type=int, default=4403)
    args = parser.parse_args()
    groups = args.groups or ["224.0.0.69", "239.0.0.69"]

    from pubsub import pub
    from meshtastic.tcp_interface import TCPInterface

    packets: list[bytes] = []
    stop = threading.Event()
    sock = join_groups(groups, args.port)
    t = threading.Thread(target=sniff, args=(sock, packets, stop), daemon=True)
    t.start()

    received: list[tuple[int | None, str]] = []

    def on_receive(packet, interface):  # noqa: ARG001
        from_num, text = packet_text(packet)
        if text:
            received.append((from_num, text))
            print(f"RX from={from_num} text={text!r}", flush=True)

    pub.subscribe(on_receive, "meshtastic.receive")
    pub.subscribe(on_receive, "meshtastic.receive.text")

    deadline = time.time() + args.timeout
    iface = None
    last_err: Exception | None = None
    while time.time() < deadline:
        try:
            iface = TCPInterface(hostname=args.host)
            last_err = None
            break
        except Exception as err:  # noqa: BLE001
            last_err = err
            time.sleep(1)
    if iface is None:
        print(f"tcp connect failed: {last_err}", file=sys.stderr)
        stop.set()
        sock.close()
        return 1
    try:
        while time.time() < deadline and getattr(iface, "myInfo", None) is None:
            time.sleep(0.2)
        print("READY", flush=True)

        got_host = False
        while time.time() < deadline:
            for from_num, text in received:
                if text == args.msg_host:
                    print(f'"from":{from_num}', flush=True)
                    got_host = True
                    break
            if got_host:
                break
            time.sleep(0.2)
        if not got_host:
            print("timeout waiting for host text", file=sys.stderr)
            print("received:", received, file=sys.stderr)
            return 1

        iface.sendText(args.msg_d, wantAck=False)
        print(f"SENT {args.msg_d!r}", flush=True)
        time.sleep(2.0)
        return 0
    finally:
        stop.set()
        try:
            if iface is not None:
                iface.close()
        except Exception:
            pass
        try:
            sock.close()
        except OSError:
            pass
        joined = ",".join(groups)
        with open(args.capture, "w", encoding="utf-8") as fh:
            fh.write(f"# meshtasticd UDP MeshPacket capture groups={joined} port={args.port}\n")
            fh.write(
                "# 224.0.0.69:4403 is 2.6/2.7 and current develop; "
                "239.0.0.69:4403 is firmware 30ff12ee\n"
            )
            for i, pkt in enumerate(packets):
                fh.write(f"{i:03d} {pkt.hex()}\n")
                print(f"UDP {i:03d} {pkt.hex()}", flush=True)


if __name__ == "__main__":
    sys.exit(main())
