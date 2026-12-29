// SPDX-License-Identifier: MIT OR Apache-2.0

use crate::config::{LocSource, SavedPosition};
use crate::{DecodeError, EncodeError, encode_pb, map_decode};
use mesh_pb::meshtastic_ as pb;
use micropb::MessageDecode;

/// Stock 2.7.26 `PositionPrecision.cpp:22-31` `truncateCoordinate`.
pub fn truncate_coordinate(coordinate: i32, precision: u8) -> i32 {
    if precision == 0 || precision >= 32 {
        return coordinate;
    }
    let shift = 32u32.saturating_sub(u32::from(precision));
    let mask = u32::MAX.checked_shl(shift).unwrap_or(0);
    let truncated = u32::from_ne_bytes(coordinate.to_ne_bytes()) & mask;
    let center = 1u32
        .checked_shl(31u32.saturating_sub(u32::from(precision)))
        .unwrap_or(0);
    i32::from_ne_bytes(truncated.wrapping_add(center).to_ne_bytes())
}

/// Stock 2.7.26 `PositionPrecision.cpp:33-48` `applyPositionPrecision`.
pub fn apply_precision(pos: SavedPosition) -> Option<SavedPosition> {
    if pos.precision_bits == 0 {
        return None;
    }
    let bits = if pos.precision_bits > 32 {
        32
    } else {
        pos.precision_bits
    };
    Some(SavedPosition {
        latitude_i: truncate_coordinate(pos.latitude_i, bits),
        longitude_i: truncate_coordinate(pos.longitude_i, bits),
        altitude: pos.altitude,
        precision_bits: bits,
        location_source: pos.location_source,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedPosition {
    pub latitude_i: Option<i32>,
    pub longitude_i: Option<i32>,
    pub altitude: Option<i32>,
    pub precision_bits: u8,
    pub location_source: LocSource,
}

pub fn encode_position(pos: SavedPosition, out: &mut [u8]) -> Result<usize, EncodeError> {
    let Some(pos) = apply_precision(pos) else {
        return Err(EncodeError::PayloadTooLong);
    };
    encode_pb(&to_pb(pos), out)
}

pub fn decode_position(bytes: &[u8]) -> Result<DecodedPosition, DecodeError> {
    let mut msg = pb::Position::default();
    msg.decode_from_bytes(bytes).map_err(map_decode)?;
    let precision_bits = u8::try_from(msg.precision_bits).unwrap_or(32);
    Ok(DecodedPosition {
        latitude_i: msg.latitude_i,
        longitude_i: msg.longitude_i,
        altitude: msg.altitude,
        precision_bits,
        location_source: LocSource::from_u32(msg.location_source.0),
    })
}

fn to_pb(pos: SavedPosition) -> pb::Position {
    pb::Position {
        latitude_i: Some(pos.latitude_i),
        longitude_i: Some(pos.longitude_i),
        altitude: pos.altitude,
        location_source: pb::Position_::LocSource(pos.location_source.as_u32()),
        precision_bits: u32::from(pos.precision_bits),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// nanopb 0.4.9 / proto3 after `applyPositionPrecision` bits=13:
    /// lat `0x12345678` → `0x12340000`, lon `0x9ABCDEF0` → `0x9ABC0000`,
    /// loc_source=MANUAL, precision_bits=13.
    const GOLDEN_FIXED_13: &[u8] = &[
        0x0D, 0x00, 0x00, 0x34, 0x12, 0x15, 0x00, 0x00, 0xBC, 0x9A, 0x28, 0x01, 0xB8, 0x01, 0x0D,
    ];

    fn pack_sfixed32(field: u32, v: i32) -> heapless::Vec<u8, 16> {
        let mut out = heapless::Vec::new();
        let tag = (field << 3) | 5;
        out.push(tag as u8).expect("tag");
        out.extend_from_slice(&v.to_le_bytes()).expect("i32");
        out
    }

    #[test]
    fn precision_truncation_table() {
        struct Case {
            name: &'static str,
            bits: u8,
            lat: i32,
            lon: i32,
            want: Option<(i32, i32, u8)>,
        }
        let raw = 0x1234_5678u32;
        let lat = i32::from_ne_bytes(raw.to_ne_bytes());
        let lon = i32::from_ne_bytes(0x9ABC_DEF0u32.to_ne_bytes());
        let t = |bits: u8, v: i32| truncate_coordinate(v, bits);
        let cases = [
            Case {
                name: "zero_strips",
                bits: 0,
                lat,
                lon,
                want: None,
            },
            Case {
                name: "full_32",
                bits: 32,
                lat,
                lon,
                want: Some((lat, lon, 32)),
            },
            Case {
                name: "clamp_above_32",
                bits: 33,
                lat,
                lon,
                want: Some((lat, lon, 32)),
            },
            Case {
                name: "bits_13",
                bits: 13,
                lat,
                lon,
                want: Some((t(13, lat), t(13, lon), 13)),
            },
            Case {
                name: "bits_1",
                bits: 1,
                lat,
                lon,
                want: Some((t(1, lat), t(1, lon), 1)),
            },
        ];
        for case in cases {
            let pos = SavedPosition {
                latitude_i: case.lat,
                longitude_i: case.lon,
                altitude: None,
                precision_bits: case.bits,
                location_source: LocSource::MANUAL,
            };
            let got = apply_precision(pos).map(|p| (p.latitude_i, p.longitude_i, p.precision_bits));
            assert_eq!(got, case.want, "{}", case.name);
        }
        let mask13 = u32::MAX << (32 - 13);
        let center13 = 1u32 << (31 - 13);
        assert_eq!(
            truncate_coordinate(lat, 13),
            i32::from_ne_bytes((raw & mask13).wrapping_add(center13).to_ne_bytes())
        );
    }

    #[test]
    fn encode_decode_table() {
        let pos = SavedPosition {
            latitude_i: lat_from_u32(0x1234_5678),
            longitude_i: lat_from_u32(0x9ABC_DEF0),
            altitude: None,
            precision_bits: 32,
            location_source: LocSource::MANUAL,
        };
        let mut buf = [0u8; 64];
        let n = encode_position(pos, &mut buf).expect("encode");
        let got = decode_position(buf.get(..n).expect("slice")).expect("decode");
        assert_eq!(
            got,
            DecodedPosition {
                latitude_i: Some(pos.latitude_i),
                longitude_i: Some(pos.longitude_i),
                altitude: None,
                precision_bits: 32,
                location_source: LocSource::MANUAL,
            }
        );
        let truncated = apply_precision(SavedPosition {
            precision_bits: 13,
            ..pos
        })
        .expect("13");
        let n = encode_position(
            SavedPosition {
                precision_bits: 13,
                ..pos
            },
            &mut buf,
        )
        .expect("enc13");
        assert_eq!(
            decode_position(buf.get(..n).expect("s")).expect("dec13"),
            DecodedPosition {
                latitude_i: Some(truncated.latitude_i),
                longitude_i: Some(truncated.longitude_i),
                altitude: None,
                precision_bits: 13,
                location_source: LocSource::MANUAL,
            }
        );
        assert_eq!(
            encode_position(
                SavedPosition {
                    precision_bits: 0,
                    ..pos
                },
                &mut buf
            ),
            Err(EncodeError::PayloadTooLong)
        );
    }

    #[test]
    fn golden_fixed_13_matches_hand_packed() {
        let pos = SavedPosition {
            latitude_i: lat_from_u32(0x1234_5678),
            longitude_i: lat_from_u32(0x9ABC_DEF0),
            altitude: None,
            precision_bits: 13,
            location_source: LocSource::MANUAL,
        };
        let truncated = apply_precision(pos).expect("13");
        let mut packed = heapless::Vec::<u8, 32>::new();
        packed
            .extend_from_slice(&pack_sfixed32(1, truncated.latitude_i))
            .expect("lat");
        packed
            .extend_from_slice(&pack_sfixed32(2, truncated.longitude_i))
            .expect("lon");
        packed.push(0x28).expect("src tag");
        packed.push(0x01).expect("manual");
        packed.push(0xB8).expect("prec tag0");
        packed.push(0x01).expect("prec tag1");
        packed.push(0x0D).expect("13");
        let mut buf = [0u8; 64];
        let n = encode_position(pos, &mut buf).expect("encode");
        assert_eq!(buf.get(..n).expect("out"), packed.as_slice());
        assert_eq!(buf.get(..n).expect("g"), GOLDEN_FIXED_13);
        assert_eq!(
            decode_position(GOLDEN_FIXED_13).expect("golden"),
            DecodedPosition {
                latitude_i: Some(truncated.latitude_i),
                longitude_i: Some(truncated.longitude_i),
                altitude: None,
                precision_bits: 13,
                location_source: LocSource::MANUAL,
            }
        );
    }

    fn lat_from_u32(v: u32) -> i32 {
        i32::from_ne_bytes(v.to_ne_bytes())
    }
}
