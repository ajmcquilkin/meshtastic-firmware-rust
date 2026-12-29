// SPDX-License-Identifier: MIT OR Apache-2.0
//! Golden AES-CTR vectors from OpenSSL 3.0.13.
//! Nonce layout matches firmware `30ff12ee` `CryptoEngine.cpp` `initNonce`.
//! RFC 3686 vectors match firmware `test/test_crypto/test_main.cpp` `test_AES_CTR`.

#[cfg(test)]
mod tests {
    use mesh_crypto::{
        CryptError, DEFAULT_PSK, InPlaceCrypt, MeshtasticAesCtr, NoopCipher, apply_ctr,
        channel_hash, expand_psk, init_nonce,
    };
    use mesh_wire::MAX_PAYLOAD;

    const PACKET_ID: u32 = 0x13B2_D662;
    const FROM: u32 = 0x0000_0929;
    const EXTRA: u32 = 0x89AB_CDEF;

    const RFC3686_AES128_KEY: [u8; 16] = [
        0xAE, 0x68, 0x52, 0xF8, 0x12, 0x10, 0x67, 0xCC, 0x4B, 0xF7, 0xA5, 0x76, 0x55, 0x77, 0xF3,
        0x9E,
    ];
    const RFC3686_AES128_NONCE: [u8; 16] = [
        0x00, 0x00, 0x00, 0x30, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x01,
    ];
    const RFC3686_AES128_CT: [u8; 16] = [
        0xE4, 0x09, 0x5D, 0x4F, 0xB7, 0xA7, 0xB3, 0x79, 0x2D, 0x61, 0x75, 0xA3, 0x26, 0x13, 0x11,
        0xB8,
    ];

    const RFC3686_AES256_KEY: [u8; 32] = [
        0x77, 0x6B, 0xEF, 0xF2, 0x85, 0x1D, 0xB0, 0x6F, 0x4C, 0x8A, 0x05, 0x42, 0xC8, 0x69, 0x6F,
        0x6C, 0x6A, 0x81, 0xAF, 0x1E, 0xEC, 0x96, 0xB4, 0xD3, 0x7F, 0xC1, 0xD6, 0x89, 0xE6, 0xC1,
        0xC1, 0x04,
    ];
    const RFC3686_AES256_NONCE: [u8; 16] = [
        0x00, 0x00, 0x00, 0x60, 0xDB, 0x56, 0x72, 0xC9, 0x7A, 0xA8, 0xF0, 0xB2, 0x00, 0x00, 0x00,
        0x01,
    ];
    const RFC3686_AES256_CT: [u8; 16] = [
        0x14, 0x5A, 0xD0, 0x1D, 0xBF, 0x82, 0x4E, 0xC7, 0x56, 0x08, 0x63, 0xDC, 0x71, 0xE3, 0xE0,
        0xC0,
    ];

    const AES128_EXTRA0: &str = "4ef2fcd7c04ab1bc6bec1c3991e95893b7bc501739f33659238e323d71379c071dd77308bef77fcc7cd77989134fb16f5a855a8b47b2c13dcb69a86f7ebe53a532534c69be8a34415ea8a300d972229ce19e5338e7a8a0198d06242b67f3c0da013ec3d32cd28d317584188b9324bfbb8cfc238637b3fd81a90162b9bd2766d1c803e754acf9485e4309f669c7db69d2d6919334cf5180995aa633c6d4221ac9da29b963ffc4ee4d47899dd91902d582db4038735ea305bd19784af0f084540c5093f8b874ef19f13e2434fcd9fbebcb7f13418e263a1aa511df3a93cfd6f51405595970d9b835d988203ad92dcf0b";
    const AES128_EXTRA: &str = "acd6ebc443948013411bf598404c2b90063caedb3fcb63ac3f13273158866ab188f948fdf170db986db585a764b9a0a44db4f79b92a3d293de2bce9f71c8aa2a674e2a225f06bb93b1c57cae8d1d376593ec6cc5d62fc31758d8e031821fec6c725fbc7707bafe3d19969377027230e16d7b869e5425b23ab8f487aac15d3b1ec33f8ed3090cbd95ee9462b3ab745f63ff33808b3f08736ad89f61380a923ea78ef94094b83d10cc92f301c9f66a9c029e414106abe9dcb6a6efe101b4fde9b8624b46b955d3b159aad08cd45dee66b1b5ae74c9b6436dd60c47c6111c6fb56296e1bf02afb56159347f208dda82f5";
    const AES256_EXTRA0: &str = "e613fb08bea8aa03aac147659b4ae28b91112ed029e07eb46bcd33dc402d9590dfefcbcb4d3403a30d8fc71e5da1b2d8afc78af233a65aa05f1ab27b9a45177ea1dd710f93c46b156302516d05dc72a382f483d7aa7f949cf03295db8347fd5316d507231fb25ffe3792046c3d50997282d19cac0901099545ffd33516b33ca91bed493a9d046c8f13ffe99d7e0ce22cfcf55d9b2e39435ece2f8c63cd54fb35678c90201da3540b2efa115c582a79b4a10a892c4a1dacc817da20ec0f3ddf3045e58b4e11319364fca59edfd66224c3105f1a15633bde3d213043a06a807a667b9cfc9e528ce8f8e4c8df31801227";
    const AES256_EXTRA: &str = "c7aa037e95fc26e800edc132b846c1ef07b67cfb57f04319ab754e0ce708a0963b331591cda117cda6507ca1118e2c405299cf8db351ad95c0a8546cf89d6f7b5d4f729b6534087124e1323a11bc6ea3ebf62e1a26eadf455ec8ff14192baed38b5e9131635e7470f4957cfe3d2e9dfe53023a9dbf41232f7277e0f7242ded32ac5c9a5b14dce72a7f859f39d464ee4964e1b1c6233894879f36131021c6544f8b3c33d88d9725bd622db656dc7df109f87d25e881c317e9b9839f0a1dbe303a74634b956059ffe2e8d9a46d1ed59e692142db43b25f4c3f41739734f2efef06eb08e32eb5ffc965ece85b5da76f43";

    fn unhex(s: &str) -> Vec<u8> {
        assert_eq!(s.len() % 2, 0, "odd hex");
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).expect("hex"))
            .collect()
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| i as u8).collect()
    }

    fn hex_encode(bytes: &[u8]) -> String {
        const DIGITS: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(bytes.len() * 2);
        for b in bytes {
            out.push(DIGITS[(b >> 4) as usize] as char);
            out.push(DIGITS[(b & 0x0F) as usize] as char);
        }
        out
    }

    fn openssl_ctr(key: &[u8], iv: &[u8], plaintext: &[u8]) -> Vec<u8> {
        let alg = if key.len() == 16 {
            "-aes-128-ctr"
        } else {
            "-aes-256-ctr"
        };
        let mut child = std::process::Command::new("openssl")
            .args([
                "enc",
                alg,
                "-K",
                &hex_encode(key),
                "-iv",
                &hex_encode(iv),
                "-nopad",
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn openssl");
        {
            let mut stdin = child.stdin.take().expect("stdin");
            std::io::Write::write_all(&mut stdin, plaintext).expect("write");
        }
        let out = child.wait_with_output().expect("wait");
        assert!(
            out.status.success(),
            "openssl failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    }

    fn assert_prefixes(cipher: &MeshtasticAesCtr, extra: u32, golden: &[u8]) {
        assert_eq!(golden.len(), MAX_PAYLOAD);
        for len in 1..=MAX_PAYLOAD {
            let mut buf = pattern(len);
            cipher
                .crypt_in_place(PACKET_ID, FROM, extra, &mut buf)
                .expect("crypt");
            assert_eq!(&buf, golden.get(..len).expect("prefix"), "len={len}");
            cipher
                .crypt_in_place(PACKET_ID, FROM, extra, &mut buf)
                .expect("decrypt");
            assert_eq!(buf, pattern(len), "round-trip len={len}");
        }
    }

    #[test]
    fn rfc3686_aes128_single_block() {
        let mut buf = *b"Single block msg";
        apply_ctr(&RFC3686_AES128_KEY, &RFC3686_AES128_NONCE, &mut buf).expect("ctr");
        assert_eq!(buf, RFC3686_AES128_CT);
    }

    #[test]
    fn rfc3686_aes256_single_block() {
        let mut buf = *b"Single block msg";
        apply_ctr(&RFC3686_AES256_KEY, &RFC3686_AES256_NONCE, &mut buf).expect("ctr");
        assert_eq!(buf, RFC3686_AES256_CT);
    }

    #[test]
    fn long_fast_channel_hash_is_eight() {
        assert_eq!(channel_hash("LongFast", &DEFAULT_PSK).as_u8(), 8);
        let expanded = expand_psk(&[0x01]).expect("psk");
        assert_eq!(channel_hash("LongFast", expanded.as_bytes()).as_u8(), 8);
    }

    #[test]
    fn meshtastic_nonce_iv_bytes() {
        assert_eq!(
            init_nonce(PACKET_ID, FROM, 0).as_slice(),
            unhex("62d6b213000000002909000000000000").as_slice()
        );
        assert_eq!(
            init_nonce(PACKET_ID, FROM, EXTRA).as_slice(),
            unhex("62d6b213efcdab892909000000000000").as_slice()
        );
    }

    #[test]
    fn aes128_payload_lengths_match_openssl_goldens() {
        let cipher = MeshtasticAesCtr::new(&DEFAULT_PSK).expect("psk");
        assert_prefixes(&cipher, 0, &unhex(AES128_EXTRA0));
        assert_prefixes(&cipher, EXTRA, &unhex(AES128_EXTRA));
    }

    #[test]
    fn aes256_payload_lengths_match_openssl_goldens() {
        let cipher = MeshtasticAesCtr::new(&RFC3686_AES256_KEY).expect("psk");
        assert_prefixes(&cipher, 0, &unhex(AES256_EXTRA0));
        assert_prefixes(&cipher, EXTRA, &unhex(AES256_EXTRA));
    }

    #[test]
    fn openssl_rechecks_committed_goldens() {
        let pt = pattern(MAX_PAYLOAD);
        let cases: [(&[u8], u32, &str); 4] = [
            (&DEFAULT_PSK, 0, AES128_EXTRA0),
            (&DEFAULT_PSK, EXTRA, AES128_EXTRA),
            (&RFC3686_AES256_KEY, 0, AES256_EXTRA0),
            (&RFC3686_AES256_KEY, EXTRA, AES256_EXTRA),
        ];
        for (key, extra, golden_hex) in cases {
            let iv = init_nonce(PACKET_ID, FROM, extra);
            let got = openssl_ctr(key, &iv, &pt);
            assert_eq!(got, unhex(golden_hex));
            for &len in &[1usize, 15, 16, 17, 100, MAX_PAYLOAD] {
                let got_n = openssl_ctr(key, &iv, &pt[..len]);
                assert_eq!(got_n, got[..len], "openssl prefix {len}");
            }
        }
    }

    #[test]
    fn noop_and_empty_psk_are_cleartext() {
        let pt = pattern(17);
        let mut a = pt.clone();
        let mut b = pt.clone();
        NoopCipher
            .crypt_in_place(PACKET_ID, FROM, 0, &mut a)
            .expect("noop");
        MeshtasticAesCtr::new(&[0x00])
            .expect("zero")
            .crypt_in_place(PACKET_ID, FROM, EXTRA, &mut b)
            .expect("zero-index");
        assert_eq!(a, pt);
        assert_eq!(b, pt);
    }

    #[test]
    fn invalid_psk_lengths() {
        for n in [2usize, 15, 17, 31, 33] {
            let psk = vec![0xAAu8; n];
            assert!(MeshtasticAesCtr::new(&psk).is_err(), "len {n}");
        }
        assert!(MeshtasticAesCtr::new(&[0x0B]).is_err());
        let nonce = init_nonce(1, 2, 0);
        let mut buf = [0u8; 1];
        assert_eq!(
            apply_ctr(&[0xAA; 7], &nonce, &mut buf),
            Err(CryptError::InvalidKey)
        );
    }

    /// `meshtastic.Data` `portnum=TEXT_MESSAGE_APP` payload `hello` `bitfield=Some(0)`.
    const DATA_HELLO_BITFIELD0: &[u8] = &[
        0x08, 0x01, 0x12, 0x05, 0x68, 0x65, 0x6c, 0x6c, 0x6f, 0x48, 0x00,
    ];
    const LONGFAST_HELLO_FROM: u32 = 0x1234_5678;
    const LONGFAST_HELLO_ID: u32 = 1;
    const LONGFAST_HELLO_CT: &[u8] = &[
        0xE7, 0x7A, 0x51, 0x9D, 0x3C, 0x49, 0x10, 0x09, 0x85, 0xCB, 0x40,
    ];

    #[test]
    fn longfast_aq_encrypts_data_hello_bitfield0() {
        let mut buf = DATA_HELLO_BITFIELD0.to_vec();
        MeshtasticAesCtr::new(&[0x01])
            .expect("psk")
            .crypt_in_place(LONGFAST_HELLO_ID, LONGFAST_HELLO_FROM, 0, &mut buf)
            .expect("crypt");
        assert_eq!(buf, LONGFAST_HELLO_CT);
        let iv = init_nonce(LONGFAST_HELLO_ID, LONGFAST_HELLO_FROM, 0);
        assert_eq!(
            openssl_ctr(&DEFAULT_PSK, &iv, DATA_HELLO_BITFIELD0),
            LONGFAST_HELLO_CT
        );
        MeshtasticAesCtr::new(&[0x01])
            .expect("psk")
            .crypt_in_place(LONGFAST_HELLO_ID, LONGFAST_HELLO_FROM, 0, &mut buf)
            .expect("decrypt");
        assert_eq!(buf, DATA_HELLO_BITFIELD0);
    }

    /// Live LongFast/`AQ==` ciphertext from `meshtastic/meshtasticd:beta`
    /// digest `sha256:23e92b1331a3a471eaef0c63cbca4365ca40b3111a9781cfdbe5a5114e5773d4`
    /// (Actions run 52403948858). `Data` is `TEXT_MESSAGE_APP` + `bitfield=Some(0)`.
    const LIVE_D_FROM: u32 = 0x0507_5360;
    const LIVE_D_ID: u32 = 0x49E8_03E5;
    const LIVE_D_CT: &[u8] = &[
        0x35, 0x5E, 0x70, 0xBD, 0xEF, 0xA3, 0xDE, 0x84, 0x8B, 0xC3, 0x5F, 0x93,
    ];
    const LIVE_D_PT: &[u8] = &[
        0x08, 0x01, 0x12, 0x06, b'f', b'r', b'o', b'm', b'-', b'd', 0x48, 0x00,
    ];
    const LIVE_HOST_FROM: u32 = 10;
    const LIVE_HOST_ID: u32 = 0x765F_1800;
    const LIVE_HOST_CT: &[u8] = &[
        0x10, 0x15, 0x52, 0x93, 0x69, 0xD8, 0x3D, 0xBB, 0x54, 0xD7, 0x64, 0xE7, 0xD3, 0xB0, 0x73,
    ];
    const LIVE_HOST_PT: &[u8] = &[
        0x08, 0x01, 0x12, 0x09, b'f', b'r', b'o', b'm', b'-', b'h', b'o', b's', b't', 0x48, 0x00,
    ];

    #[test]
    fn live_meshtasticd_longfast_aq_text_decrypts() {
        let mut d = LIVE_D_CT.to_vec();
        MeshtasticAesCtr::new(&[0x01])
            .expect("psk")
            .crypt_in_place(LIVE_D_ID, LIVE_D_FROM, 0, &mut d)
            .expect("d");
        assert_eq!(d, LIVE_D_PT);
        let iv = init_nonce(LIVE_D_ID, LIVE_D_FROM, 0);
        assert_eq!(openssl_ctr(&DEFAULT_PSK, &iv, LIVE_D_PT), LIVE_D_CT);

        let mut h = LIVE_HOST_CT.to_vec();
        MeshtasticAesCtr::new(&[0x01])
            .expect("psk")
            .crypt_in_place(LIVE_HOST_ID, LIVE_HOST_FROM, 0, &mut h)
            .expect("h");
        assert_eq!(h, LIVE_HOST_PT);
        let iv = init_nonce(LIVE_HOST_ID, LIVE_HOST_FROM, 0);
        assert_eq!(openssl_ctr(&DEFAULT_PSK, &iv, LIVE_HOST_PT), LIVE_HOST_CT);
    }

    #[test]
    fn empty_buffer_is_ok() {
        let cipher = MeshtasticAesCtr::new(&DEFAULT_PSK).expect("psk");
        let mut buf = [];
        cipher
            .crypt_in_place(PACKET_ID, FROM, 0, &mut buf)
            .expect("empty");
    }
}
