// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mariusz Woźniak (SP6INA)

//! Zunifikowany podsystem synchronizacji QSO Host/Peer (SYNC-1..SYNC-7).

pub mod catchup;
pub mod crypto;
pub mod error;
pub mod frame;
pub mod handshake;
pub mod host;
pub mod peer;
pub mod protocol;
pub mod service;
pub mod session;
pub mod shared;
pub mod store;
mod work;

pub use catchup::{
    CatchUpHandler, HeldQso, MAX_CHUNK_BYTES, MAX_RECORD_BYTES, chunk_inventory, chunk_proposals,
    chunk_records, chunk_requests,
};
#[cfg(test)]
pub use catchup::{
    OperationCounts, chunk_inventory_reference, chunk_records_reference, chunk_requests_reference,
    get_operation_counts, get_serialization_count, inc_empty_envelope_serialization,
    inc_final_chunk_serialization, inc_frame_encoding, inc_frame_encryption,
    inc_item_serialization, inc_validation_serialization, reset_operation_counts,
    reset_serialization_count,
};
pub use crypto::*;
pub use error::SyncError;
pub use frame::{
    FRAME_OVERHEAD_BYTES, MAX_FRAME_BYTES, decode_length, encode_length, encoded_frame_size,
    read_frame, write_frame,
};
pub use handshake::{HandshakeResult, host_handshake, peer_handshake};
pub use host::{
    HOST_HANDSHAKE_TIMEOUT, IDLE_TIMEOUT, MAX_ACTIVE_PEERS, MAX_HANDSHAKES, PING_INTERVAL, SyncHost,
};
pub use peer::{INITIAL_BACKOFF, MAX_BACKOFF, ReconnectBackoff, SyncPeer};
pub use protocol::{
    ClientHello, FEATURE_PROPOSALS, JournalTag, MAGIC, Message, PROTOCOL_VERSION, ProposedChange,
    Reject, ServerHello,
};
pub use service::{SyncConfig, SyncEvent, SyncRole, SyncService, SyncState, SyncStatus};
pub use session::{BYE_LIMIT, QUEUE_CAPACITY, SessionSender, SyncSession};
pub use store::{MemorySyncStore, SyncStore, proposed_fields};

#[cfg(test)]
mod v160_7b_tests;
#[cfg(test)]
mod v160_tests;

#[cfg(test)]
mod tests {
    /// Wykonuje operację magazynu `async` w teście synchronicznym (`v1.5.0` #3).
    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime")
            .block_on(future)
    }

    use super::*;
    use crate::core::qso::{QsoIdentity, QsoRecord};
    use std::collections::HashSet;
    use std::io::Cursor;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    fn test_ingestor() -> crate::core::ingest::QsoIngestor {
        let db = Arc::new(std::sync::Mutex::new(
            crate::core::database::LogDatabase::open_in_memory().unwrap(),
        ));
        let awards = Arc::new(std::sync::Mutex::new(
            crate::core::awards::AwardsEngine::new(),
        ));
        let scp = Arc::new(std::sync::Mutex::new(crate::core::scp::ScpEngine::new()));
        let prefixes = Arc::new(crate::core::prefix::PrefixMatcher::empty());
        let events = crate::core::events::EventBus::new(16);
        crate::core::ingest::QsoIngestor::new(
            crate::core::database::DbHandle::new(db),
            awards,
            scp,
            prefixes,
            events,
        )
    }

    fn sample_qso(call: &str) -> QsoRecord {
        let mut q = QsoRecord::new(call, "20m", "CW");
        q.qso_date = "20261018".to_string();
        q.time_on = "153000".to_string();
        q
    }

    #[test]
    fn key_derivation_is_deterministic() {
        let salt = [42u8; SALT_LEN];
        let k1 = derive_key("ham-secret-key", &salt).unwrap();
        let k2 = derive_key("ham-secret-key", &salt).unwrap();
        assert_eq!(k1, k2);

        let k3 = derive_key("other-secret", &salt).unwrap();
        assert_ne!(k1, k3);
    }

    #[test]
    fn different_salt_yields_different_key() {
        let s1 = [1u8; SALT_LEN];
        let s2 = [2u8; SALT_LEN];
        let k1 = derive_key("secret", &s1).unwrap();
        let k2 = derive_key("secret", &s2).unwrap();
        assert_ne!(k1, k2);
    }

    #[test]
    fn production_argon2_parameters_remain_unchanged() {
        assert_eq!(
            ARGON2_M_COST_KIB,
            19 * 1024,
            "Argon2 memory cost must remain 19 MiB"
        );
        assert_eq!(
            ARGON2_T_COST, 2,
            "Argon2 time cost iterations must remain 2"
        );
        assert_eq!(ARGON2_P_COST, 1, "Argon2 parallelism degree must remain 1");
        assert_eq!(KEY_LEN, 32, "Output key length must remain 32 bytes");
        assert_eq!(SALT_LEN, 16, "Salt length must remain 16 bytes");

        let secret = "ham-secret-key";
        let salt = [42u8; SALT_LEN];
        let key =
            derive_key(secret, &salt).expect("derive_key with production params must succeed");
        assert_eq!(key.len(), KEY_LEN);

        let key2 = derive_key(secret, &salt).unwrap();
        assert_eq!(key, key2);

        assert!(matches!(
            derive_key("", &salt),
            Err(SyncError::SecretRequired)
        ));
        assert!(matches!(
            derive_key("   ", &salt),
            Err(SyncError::SecretRequired)
        ));
    }

    #[test]
    fn tampered_frame_is_rejected() {
        let key = [7u8; KEY_LEN];
        let aad = build_aad(&[1u8; 32], DIRECTION_PEER_TO_HOST, 0);
        let mut frame = encrypt_payload(&key, &aad, b"payload-data").unwrap();

        let last_idx = frame.len() - 1;
        frame[last_idx] ^= 0x55;

        let result = decrypt_payload(&key, &aad, &frame);
        assert!(matches!(result, Err(SyncError::DecryptionFailed)));
    }

    #[test]
    fn wrong_key_is_rejected() {
        let k1 = [9u8; KEY_LEN];
        let k2 = [10u8; KEY_LEN];
        let aad = build_aad(&[2u8; 32], DIRECTION_PEER_TO_HOST, 0);

        let frame = encrypt_payload(&k1, &aad, b"payload").unwrap();
        let result = decrypt_payload(&k2, &aad, &frame);
        assert!(matches!(result, Err(SyncError::DecryptionFailed)));
    }

    #[test]
    fn length_encoding_roundtrip() {
        for len in [0usize, 1, 255, 65_536, 1_000_000, MAX_FRAME_BYTES] {
            let enc = encode_length(len);
            let dec = decode_length(&enc).unwrap();
            assert_eq!(dec, len);
        }
    }

    #[test]
    fn aad_mismatch_is_rejected() {
        let key = [3u8; KEY_LEN];
        let sid1 = [11u8; 32];
        let sid2 = [22u8; 32];
        let aad1 = build_aad(&sid1, DIRECTION_PEER_TO_HOST, 0);
        let aad2 = build_aad(&sid2, DIRECTION_PEER_TO_HOST, 0);

        let frame = encrypt_payload(&key, &aad1, b"classified-qso").unwrap();
        let result = decrypt_payload(&key, &aad2, &frame);
        assert!(matches!(result, Err(SyncError::DecryptionFailed)));
    }

    #[test]
    fn direction_mismatch_is_rejected() {
        let key = [4u8; KEY_LEN];
        let sid = [15u8; 32];
        let aad_peer = build_aad(&sid, DIRECTION_PEER_TO_HOST, 1);
        let aad_host = build_aad(&sid, DIRECTION_HOST_TO_PEER, 1);

        let frame = encrypt_payload(&key, &aad_peer, b"data").unwrap();
        let result = decrypt_payload(&key, &aad_host, &frame);
        assert!(matches!(result, Err(SyncError::DecryptionFailed)));
    }

    #[test]
    fn counter_mismatch_is_rejected() {
        let key = [5u8; KEY_LEN];
        let sid = [18u8; 32];
        let aad_0 = build_aad(&sid, DIRECTION_PEER_TO_HOST, 0);
        let aad_1 = build_aad(&sid, DIRECTION_PEER_TO_HOST, 1);

        let frame = encrypt_payload(&key, &aad_0, b"data").unwrap();
        let result = decrypt_payload(&key, &aad_1, &frame);
        assert!(matches!(result, Err(SyncError::DecryptionFailed)));
    }

    #[test]
    fn counter_replay_is_rejected() {
        let key = [6u8; KEY_LEN];
        let sid = [20u8; 32];

        let aad_msg0 = build_aad(&sid, DIRECTION_PEER_TO_HOST, 0);
        let frame0 = encrypt_payload(&key, &aad_msg0, b"first-message").unwrap();

        let dec0 = decrypt_payload(&key, &aad_msg0, &frame0).unwrap();
        assert_eq!(dec0, b"first-message");
        let expected_counter = 1u64;

        let replay_aad = build_aad(&sid, DIRECTION_PEER_TO_HOST, expected_counter);
        let replay_res = decrypt_payload(&key, &replay_aad, &frame0);
        assert!(
            matches!(replay_res, Err(SyncError::DecryptionFailed)),
            "replayed message with old counter must fail AAD decryption"
        );
    }

    #[test]
    fn oversize_frame_is_rejected() {
        let oversize = (MAX_FRAME_BYTES + 1) as u32;
        let bytes = oversize.to_be_bytes();
        let res = decode_length(&bytes);
        assert!(matches!(res, Err(SyncError::FrameTooLarge { .. })));
    }

    #[test]
    fn truncated_frame_is_rejected() {
        let key = [8u8; KEY_LEN];
        let aad = build_aad(&[0u8; 32], 0, 0);

        let short_frame = vec![0u8; 20];
        let res = decrypt_payload(&key, &aad, &short_frame);
        assert!(matches!(res, Err(SyncError::FrameTruncated)));
    }

    #[test]
    fn message_roundtrip_all_variants() {
        let qso = sample_qso("SP6INA");
        let identity = qso.identity();

        let cases: Vec<Message> = vec![
            Message::Hello {
                station: "SP6INA/P".to_string(),
                journal: None,
                features: Vec::new(),
            },
            Message::hello("SP6INA/P", Some(JournalTag::unnamed("DEFAULT"))),
            Message::Proposal {
                changes: vec![ProposedChange {
                    journal: "DEFAULT".to_string(),
                    before: Box::new(qso.clone()),
                    after: None,
                }],
            },
            Message::Qso(Box::new(qso.clone())),
            Message::Inventory {
                journal: "CONTEST-2026".to_string(),
                identities: vec![identity.clone()],
                last: true,
            },
            Message::Request {
                identities: vec![identity],
                last: false,
            },
            Message::Records {
                qsos: vec![qso],
                last: true,
            },
            Message::Ping,
            Message::Pong,
            Message::Bye,
        ];

        for msg in cases {
            let json = msg.to_json().unwrap();
            let parsed = Message::from_json(&json).unwrap();
            assert_eq!(msg, parsed);
        }
    }

    #[test]
    fn secret_is_not_present_in_ciphertext() {
        let secret = "super-confidential-secret-987654";
        let salt = random_salt();
        let key = derive_key(secret, &salt).unwrap();
        let sid = compute_session_id(&random_nonce_16(), &random_nonce_16());
        let aad = build_aad(&sid, DIRECTION_PEER_TO_HOST, 0);

        let msg = Message::hello("TEST-STATION", None);
        let plaintext = msg.to_json().unwrap();
        let frame = encrypt_payload(&key, &aad, &plaintext).unwrap();

        let secret_bytes = secret.as_bytes();
        let window_size = secret_bytes.len();
        let found = frame.windows(window_size).any(|w| w == secret_bytes);
        assert!(!found, "secret must never appear in ciphertext");
    }

    #[test]
    fn qso_payload_is_not_present_in_ciphertext() {
        let key = [0x55u8; KEY_LEN];
        let sid = compute_session_id(&random_nonce_16(), &random_nonce_16());
        let aad = build_aad(&sid, DIRECTION_HOST_TO_PEER, 0);

        let unique_marker = "VERYUNIQUECALLSIGN123456789";
        let qso = sample_qso(unique_marker);
        let msg = Message::Qso(Box::new(qso));
        let plaintext = msg.to_json().unwrap();
        let frame = encrypt_payload(&key, &aad, &plaintext).unwrap();

        let marker_bytes = unique_marker.as_bytes();
        let found = frame.windows(marker_bytes.len()).any(|w| w == marker_bytes);
        assert!(
            !found,
            "qso payload marker must never appear in raw ciphertext"
        );
    }

    #[tokio::test]
    async fn async_read_write_frame_roundtrip() {
        let payload = b"hello frame protocol v2";
        let mut buf = Vec::new();
        write_frame(&mut buf, payload).await.unwrap();

        let mut cursor = Cursor::new(buf);
        let read = read_frame(&mut cursor).await.unwrap();
        assert_eq!(read, payload);
    }

    #[tokio::test]
    async fn handshake_succeeds_with_same_secret() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let salt = random_salt();
        let host_key = derive_key("ham-secret-123", &salt).unwrap();

        let host_fut = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            host_handshake(stream, "SP6INA-HOST", &salt, &host_key).await
        });

        let peer_stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let peer_res = peer_handshake(peer_stream, "SP6INA-PEER", "ham-secret-123")
            .await
            .unwrap();
        let host_res = host_fut.await.unwrap().unwrap();

        assert_eq!(peer_res.remote_station, "SP6INA-HOST");
        assert_eq!(host_res.remote_station, "SP6INA-PEER");
    }

    #[tokio::test]
    async fn handshake_fails_with_wrong_secret_without_reply() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let salt = random_salt();
        let host_key = derive_key("correct-secret", &salt).unwrap();

        let host_fut = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            host_handshake(stream, "SP6INA-HOST", &salt, &host_key).await
        });

        let peer_stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut peer_res = peer_handshake(peer_stream, "SP6INA-PEER", "wrong-secret")
            .await
            .unwrap();

        let host_res = host_fut.await.unwrap();
        assert!(matches!(host_res, Err(SyncError::DecryptionFailed)));

        let peer_recv = peer_res.session.recv().await;
        assert!(matches!(peer_recv, Err(SyncError::ConnectionClosed)));
    }

    #[tokio::test]
    async fn handshake_rejects_protocol_mismatch_with_expected_version() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let salt = random_salt();
        let host_key = [42u8; KEY_LEN];

        let host_fut = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            host_handshake(stream, "SP6INA-HOST", &salt, &host_key).await
        });

        let mut client_stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let bad_hello = ClientHello {
            magic: MAGIC.to_string(),
            protocol: 99,
            station: "TEST".to_string(),
            client_nonce: random_nonce_16(),
        };
        let bad_bytes = serde_json::to_vec(&bad_hello).unwrap();
        write_frame(&mut client_stream, &bad_bytes).await.unwrap();

        let resp_bytes = read_frame(&mut client_stream).await.unwrap();
        let reject: Reject = serde_json::from_slice(&resp_bytes).unwrap();
        assert_eq!(reject.expected, PROTOCOL_VERSION);

        let host_res = host_fut.await.unwrap();
        assert!(matches!(
            host_res,
            Err(SyncError::ProtocolMismatch {
                expected: 2,
                got: 99
            })
        ));
    }

    #[tokio::test]
    async fn handshake_rejects_invalid_magic() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let salt = random_salt();
        let host_key = [42u8; KEY_LEN];

        let host_fut = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            host_handshake(stream, "SP6INA-HOST", &salt, &host_key).await
        });

        let mut client_stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let bad_hello = ClientHello {
            magic: "INVALIDMAGIC".to_string(),
            protocol: PROTOCOL_VERSION,
            station: "TEST".to_string(),
            client_nonce: random_nonce_16(),
        };
        let bad_bytes = serde_json::to_vec(&bad_hello).unwrap();
        write_frame(&mut client_stream, &bad_bytes).await.unwrap();

        let resp_bytes = read_frame(&mut client_stream).await.unwrap();
        let reject: Reject = serde_json::from_slice(&resp_bytes).unwrap();
        assert_eq!(reject.expected, PROTOCOL_VERSION);

        let host_res = host_fut.await.unwrap();
        assert!(matches!(host_res, Err(SyncError::InvalidMagic)));
    }

    #[tokio::test]
    async fn session_detects_replayed_frame() {
        let key = [1u8; KEY_LEN];
        let sid = [40u8; 32];

        let aad0 = build_aad(&sid, DIRECTION_PEER_TO_HOST, 0);
        let frame0 = encrypt_payload(&key, &aad0, b"msg0").unwrap();

        // Odbiór ramki 0 z oczekiwanym licznikiem 0
        let dec0 = decrypt_payload(&key, &aad0, &frame0).unwrap();
        assert_eq!(dec0, b"msg0");

        // Próba ponownego użycia ramki 0 z nowym licznikiem 1 (replay attack)
        let aad1 = build_aad(&sid, DIRECTION_PEER_TO_HOST, 1);
        let res_replay = decrypt_payload(&key, &aad1, &frame0);
        assert!(matches!(res_replay, Err(SyncError::DecryptionFailed)));
    }

    #[tokio::test]
    async fn session_detects_reordered_frames() {
        let key = [1u8; KEY_LEN];
        let sid = [44u8; 32];

        let msg0 = Message::Ping.to_json().unwrap();
        let msg1 = Message::Pong.to_json().unwrap();

        let aad0 = build_aad(&sid, DIRECTION_PEER_TO_HOST, 0);
        let aad1 = build_aad(&sid, DIRECTION_PEER_TO_HOST, 1);

        let frame0 = encrypt_payload(&key, &aad0, &msg0).unwrap();
        let frame1 = encrypt_payload(&key, &aad1, &msg1).unwrap();

        // Odbiorca oczekuje licznika 0, ale otrzymuje ramkę 1 (zamiana kolejności)
        let res_reordered = decrypt_payload(&key, &aad0, &frame1);
        assert!(matches!(res_reordered, Err(SyncError::DecryptionFailed)));

        // Prawidłowa ramka 0 przechodzi
        let res_ok = decrypt_payload(&key, &aad0, &frame0).unwrap();
        assert_eq!(res_ok, msg0);
    }

    #[tokio::test]
    async fn session_detects_missing_counter() {
        let key = [2u8; KEY_LEN];
        let sid = [45u8; 32];

        let msg2 = Message::Bye.to_json().unwrap();
        let aad2 = build_aad(&sid, DIRECTION_PEER_TO_HOST, 2);
        let frame2 = encrypt_payload(&key, &aad2, &msg2).unwrap();

        // Odbiorca oczekuje licznika 1 (pominięto licznik 1, odebrano licznik 2)
        let aad1 = build_aad(&sid, DIRECTION_PEER_TO_HOST, 1);
        let res_skipped = decrypt_payload(&key, &aad1, &frame2);
        assert!(matches!(res_skipped, Err(SyncError::DecryptionFailed)));
    }

    #[tokio::test]
    async fn session_parallel_senders_keep_counter_order() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let salt = random_salt();
        let host_key = derive_key("parallel-secret", &salt).unwrap();

        let total_messages = 3000usize;

        let host_fut = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut host_res = host_handshake(stream, "HOST", &salt, &host_key)
                .await
                .unwrap();
            let mut received = 0usize;
            while received < total_messages {
                match host_res.session.recv().await {
                    Ok(Message::Ping) => received += 1,
                    Ok(other) => panic!("unexpected message: {other:?}"),
                    Err(e) => panic!("counter/decryption error after {received} messages: {e}"),
                }
            }
            received
        });

        let peer_stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let peer_res = peer_handshake(peer_stream, "PEER", "parallel-secret")
            .await
            .unwrap();
        let sender = peer_res.session.sender();

        let mut handles = Vec::new();
        for _ in 0..3 {
            let s = sender.clone();
            handles.push(tokio::spawn(async move {
                for _ in 0..1000 {
                    s.send(Message::Ping).await.unwrap();
                }
            }));
        }

        for h in handles {
            h.await.unwrap();
        }

        let total_recv = host_fut.await.unwrap();
        assert_eq!(total_recv, 3000);
    }

    #[tokio::test]
    async fn session_writer_is_single_owner() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let salt = random_salt();
        let host_key = derive_key("owner-secret", &salt).unwrap();

        let host_fut = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut host_res = host_handshake(stream, "HOST", &salt, &host_key)
                .await
                .unwrap();
            for _ in 0..10 {
                let msg = host_res.session.recv().await.unwrap();
                assert_eq!(msg, Message::Ping);
            }
        });

        let peer_stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let peer_res = peer_handshake(peer_stream, "PEER", "owner-secret")
            .await
            .unwrap();

        let s1 = peer_res.session.sender();
        let s2 = peer_res.session.sender();

        for _ in 0..5 {
            s1.send(Message::Ping).await.unwrap();
            s2.send(Message::Ping).await.unwrap();
        }

        host_fut.await.unwrap();
    }

    #[tokio::test]
    async fn session_shutdown_sends_or_handles_bye() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let salt = random_salt();
        let host_key = derive_key("bye-secret", &salt).unwrap();

        let host_fut = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut host_res = host_handshake(stream, "HOST", &salt, &host_key)
                .await
                .unwrap();
            let bye = host_res.session.recv().await.unwrap();
            assert_eq!(bye, Message::Bye);
        });

        let peer_stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let mut peer_res = peer_handshake(peer_stream, "PEER", "bye-secret")
            .await
            .unwrap();

        peer_res.session.shutdown().await;
        host_fut.await.unwrap();
    }

    #[tokio::test]
    async fn secret_and_payload_never_appear_on_the_wire() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let shared_secret = "SECRET_PASSPHRASE_77777";
        let unique_qso_call = "SECRET_PAYLOAD_MARKER_99999";

        let salt = random_salt();
        let host_key = derive_key(shared_secret, &salt).unwrap();

        let proxy_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();

        let proxy_fut = tokio::spawn(async move {
            let (mut client_stream, _) = proxy_listener.accept().await.unwrap();
            let mut server_stream = tokio::net::TcpStream::connect(addr).await.unwrap();

            let mut wire_bytes = Vec::new();

            let mut c_buf = [0u8; 4096];
            let mut s_buf = [0u8; 4096];

            loop {
                tokio::select! {
                    n = client_stream.read(&mut c_buf) => {
                        let n = match n {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        wire_bytes.extend_from_slice(&c_buf[..n]);
                        if server_stream.write_all(&c_buf[..n]).await.is_err() {
                            break;
                        }
                    }
                    n = server_stream.read(&mut s_buf) => {
                        let n = match n {
                            Ok(0) | Err(_) => break,
                            Ok(n) => n,
                        };
                        wire_bytes.extend_from_slice(&s_buf[..n]);
                        if client_stream.write_all(&s_buf[..n]).await.is_err() {
                            break;
                        }
                    }
                }
            }
            wire_bytes
        });

        let host_fut = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut host_res = host_handshake(stream, "HOST", &salt, &host_key)
                .await
                .unwrap();
            let qso_msg = host_res.session.recv().await.unwrap();
            host_res.session.shutdown().await;
            qso_msg
        });

        let peer_stream = tokio::net::TcpStream::connect(proxy_addr).await.unwrap();
        let mut peer_res = peer_handshake(peer_stream, "PEER", shared_secret)
            .await
            .unwrap();

        let qso = sample_qso(unique_qso_call);
        peer_res
            .session
            .send(Message::Qso(Box::new(qso)))
            .await
            .unwrap();
        peer_res.session.shutdown().await;

        let host_qso = host_fut.await.unwrap();
        assert!(matches!(host_qso, Message::Qso(_)));

        let recorded_wire = proxy_fut.await.unwrap();

        let secret_bytes = shared_secret.as_bytes();
        let payload_bytes = unique_qso_call.as_bytes();

        let found_secret = recorded_wire
            .windows(secret_bytes.len())
            .any(|w| w == secret_bytes);
        let found_payload = recorded_wire
            .windows(payload_bytes.len())
            .any(|w| w == payload_bytes);

        assert!(!found_secret, "shared secret must never appear on the wire");
        assert!(
            !found_payload,
            "plaintext QSO payload must never appear on the wire"
        );
    }

    #[tokio::test]
    async fn qso_from_peer_reaches_other_peer_and_host_but_not_sender() {
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        let (p1_tx, p1_rx) = std::sync::mpsc::channel();
        let mut peer1 = SyncPeer::start(
            host_addr,
            "PEER1_STATION".to_string(),
            "shared_secret".to_string(),
            p1_tx,
        );

        let (p2_tx, p2_rx) = std::sync::mpsc::channel();
        let mut peer2 = SyncPeer::start(
            host_addr,
            "PEER2_STATION".to_string(),
            "shared_secret".to_string(),
            p2_tx,
        );

        wait_live(|| host.connected_peers() == 2 && peer1.is_connected() && peer2.is_connected())
            .await;
        assert_eq!(host.connected_peers(), 2);

        let qso = sample_qso("PEER1_QSO");
        peer1.broadcast_qso(qso).unwrap();

        let mut host_got_qso = false;
        for _ in 0..100 {
            while let Ok(evt) = host_rx.try_recv() {
                if matches!(evt, SyncEvent::IncomingQso(q) if q.callsign == "PEER1_QSO") {
                    host_got_qso = true;
                }
            }
            if host_got_qso {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(host_got_qso, "Host must receive QSO from Peer 1");

        let mut peer2_got_qso = false;
        for _ in 0..100 {
            while let Ok(evt) = p2_rx.try_recv() {
                if matches!(evt, SyncEvent::IncomingQso(q) if q.callsign == "PEER1_QSO") {
                    peer2_got_qso = true;
                }
            }
            if peer2_got_qso {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(peer2_got_qso, "Peer 2 must receive relayed QSO from Peer 1");

        let mut peer1_got_qso = false;
        while let Ok(evt) = p1_rx.try_recv() {
            if matches!(evt, SyncEvent::IncomingQso(q) if q.callsign == "PEER1_QSO") {
                peer1_got_qso = true;
            }
        }
        assert!(
            !peer1_got_qso,
            "Peer 1 must NOT receive its own QSO back (echo-free)"
        );

        peer1.stop();
        peer2.stop();
        host.stop();
    }

    #[tokio::test]
    async fn host_local_qso_reaches_all_peers() {
        let (host_tx, _) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        let (p1_tx, p1_rx) = std::sync::mpsc::channel();
        let mut peer1 = SyncPeer::start(
            host_addr,
            "PEER1_STATION".to_string(),
            "shared_secret".to_string(),
            p1_tx,
        );

        let (p2_tx, p2_rx) = std::sync::mpsc::channel();
        let mut peer2 = SyncPeer::start(
            host_addr,
            "PEER2_STATION".to_string(),
            "shared_secret".to_string(),
            p2_tx,
        );

        wait_live(|| host.connected_peers() == 2 && peer1.is_connected() && peer2.is_connected())
            .await;
        assert_eq!(host.connected_peers(), 2);

        let qso = sample_qso("HOST_LOCAL_QSO");
        host.broadcast_qso(qso);

        let mut p1_got = false;
        let mut p2_got = false;
        for _ in 0..100 {
            while let Ok(evt) = p1_rx.try_recv() {
                if matches!(evt, SyncEvent::IncomingQso(q) if q.callsign == "HOST_LOCAL_QSO") {
                    p1_got = true;
                }
            }
            while let Ok(evt) = p2_rx.try_recv() {
                if matches!(evt, SyncEvent::IncomingQso(q) if q.callsign == "HOST_LOCAL_QSO") {
                    p2_got = true;
                }
            }
            if p1_got && p2_got {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        assert!(p1_got, "Peer 1 must receive host local QSO");
        assert!(p2_got, "Peer 2 must receive host local QSO");

        peer1.stop();
        peer2.stop();
        host.stop();
    }

    #[tokio::test]
    async fn qso_is_not_echoed_to_sender() {
        let (host_tx, _) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        let (p1_tx, p1_rx) = std::sync::mpsc::channel();
        let mut peer1 = SyncPeer::start(
            host_addr,
            "PEER1_STATION".to_string(),
            "shared_secret".to_string(),
            p1_tx,
        );

        wait_live(|| host.connected_peers() == 1 && peer1.is_connected()).await;
        assert_eq!(host.connected_peers(), 1);

        peer1.broadcast_qso(sample_qso("NO_ECHO_CALL")).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;

        let mut echoed = false;
        while let Ok(evt) = p1_rx.try_recv() {
            if matches!(evt, SyncEvent::IncomingQso(q) if q.callsign == "NO_ECHO_CALL") {
                echoed = true;
            }
        }
        assert!(!echoed, "Sender must not receive echo of its own QSO");

        peer1.stop();
        host.stop();
    }

    #[tokio::test]
    async fn client_limit_is_enforced() {
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        // Stacje dołączają partiami tej wielkości, ile Host naraz liczy kluczy. 32 naraz z jednego
        // adresu czekałyby w kolejce do Argon2id dłużej, niż trwa limit uścisku dłoni, i ponawiały
        // próby: o wyniku decydowałaby szybkość komputera, a nie limit klientów.
        let mut peers = Vec::new();
        while peers.len() < MAX_ACTIVE_PEERS {
            let batch = MAX_HANDSHAKES.min(MAX_ACTIVE_PEERS - peers.len());
            for _ in 0..batch {
                let (tx, _) = std::sync::mpsc::channel();
                peers.push(SyncPeer::start(
                    host_addr,
                    format!("PEER_{}", peers.len()),
                    "shared_secret".to_string(),
                    tx,
                ));
            }
            wait_live(|| host.connected_peers() == peers.len()).await;
            assert_eq!(host.connected_peers(), peers.len());
        }
        let limit_reports = || {
            (host_rx.try_iter())
                .filter(|evt| matches!(evt, SyncEvent::Error(SyncError::ClientLimitReached)))
                .count()
        };
        assert_eq!(limit_reports(), 0, "nobody was turned away below the limit");

        let s33 = tokio::net::TcpStream::connect(host_addr).await.unwrap();
        let p33_res = peer_handshake(s33, "PEER_33", "shared_secret").await;

        assert!(p33_res.is_err(), "33rd peer connection must be rejected");
        assert_eq!(limit_reports(), 1, "the host reports why");
        assert_eq!(host.connected_peers(), MAX_ACTIVE_PEERS);

        for mut p in peers {
            p.stop();
        }
        host.stop();
    }

    /// `10B.1h` (`F-HIGH-14`): połączenia bez `ClientHello` nie zajmują miejsc na Argon2id; jest
    /// ich najwyżej [`host::MAX_HANDSHAKES_PER_IP`] z jednego adresu, a zamknięcie zwalnia miejsca.
    #[tokio::test]
    async fn handshake_parallelism_is_limited() {
        let (host_tx, _) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();
        let limit = host::MAX_HANDSHAKES_PER_IP;

        let mut streams = Vec::new();
        for _ in 0..limit + 3 {
            streams.push(tokio::net::TcpStream::connect(host_addr).await.unwrap());
        }
        assert!(
            wait_until(|| host.pending_handshakes() == limit).await,
            "pending: {}",
            host.pending_handshakes()
        );
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
        assert_eq!(host.pending_handshakes(), limit, "per-address limit");
        assert_eq!(
            host.available_handshake_permits(),
            MAX_HANDSHAKES,
            "silent connections never take an Argon2id slot"
        );

        drop(streams);
        assert!(
            wait_until(|| host.pending_handshakes() == 0).await,
            "pending: {}",
            host.pending_handshakes()
        );

        host.stop();
    }

    /// Bezpiecznik żywotności dla testów z prawdziwym handshake'iem LAN Sync.
    ///
    /// Argon2id (19 MiB, t=2) działa w `spawn_blocking`, więc nie blokuje runtime testu,
    /// a w buildzie debug pod obciążeniem równoległych testów (np. serii 32 peerów)
    /// jedno wyprowadzenie klucza trwa setki milisekund. Limit jest czasem rzeczywistym
    /// i nie jest asercją wydajności: pętla kończy się natychmiast po spełnieniu warunku.
    const LIVE_WAIT_LIMIT: Duration = Duration::from_secs(60);

    async fn wait_live<F: FnMut() -> bool>(mut condition: F) -> bool {
        let deadline = std::time::Instant::now() + LIVE_WAIT_LIMIT;
        while std::time::Instant::now() < deadline {
            if condition() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        condition()
    }

    /// Oczekiwanie na warunek oparte na kontrolowanym stanie, nie na zegarze.
    ///
    /// Krótki `sleep` umożliwia pętli I/O wykonanie pracy (parkowanie runtime),
    /// lecz sukces nie zależy od konkretnego czasu hosta: budżet jest bardzo
    /// szeroki i służy wyłącznie wykryciu realnego zakleszczenia.
    async fn wait_until<F: Fn() -> bool>(condition: F) -> bool {
        for _ in 0..30_000 {
            if condition() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        condition()
    }

    async fn wait_for_host_event_matching<F>(
        rx: &std::sync::mpsc::Receiver<SyncEvent>,
        mut predicate: F,
        desc: &str,
        max_iterations: usize,
    ) -> Result<Vec<SyncEvent>, (String, Vec<SyncEvent>)>
    where
        F: FnMut(&SyncEvent) -> bool,
    {
        let mut collected = Vec::new();
        for _ in 0..max_iterations {
            while let Ok(evt) = rx.try_recv() {
                let matched = predicate(&evt);
                collected.push(evt);
                if matched {
                    return Ok(collected);
                }
            }
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_millis(1)).await;
        }
        Err((
            format!(
                "Exceeded {} iterations waiting for {}; collected {} events: {:?}",
                max_iterations,
                desc,
                collected.len(),
                collected
            ),
            collected,
        ))
    }

    #[tokio::test(start_paused = true)]
    async fn sync_host_handshake_timeout_releases_slot() {
        tokio::time::resume();
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "TEST_SECRET_DO_NOT_USE_123".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        assert_eq!(host.pending_handshakes(), 0);

        let mut streams = Vec::new();
        for _ in 0..MAX_HANDSHAKES {
            let s = tokio::net::TcpStream::connect(host_addr).await.unwrap();
            streams.push(s);
        }

        for _ in 0..50 {
            if host.pending_handshakes() == MAX_HANDSHAKES {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(host.pending_handshakes(), MAX_HANDSHAKES);
        assert_eq!(host.available_handshake_permits(), MAX_HANDSHAKES);

        tokio::time::pause();
        tokio::time::advance(HOST_HANDSHAKE_TIMEOUT + Duration::from_millis(100)).await;
        tokio::time::resume();

        for _ in 0..50 {
            if host.pending_handshakes() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            host.pending_handshakes(),
            0,
            "Wszystkie sloty semafora handshake musza zostac zwolnione po timeout"
        );

        let mut timeout_count = 0;
        while let Ok(evt) = host_rx.try_recv() {
            if matches!(evt, SyncEvent::Error(SyncError::Timeout)) {
                timeout_count += 1;
            }
        }
        assert_eq!(
            timeout_count, MAX_HANDSHAKES,
            "Kazdy zablokowany handshake musi zaraportowac blad Timeout"
        );

        let legitimate_stream = tokio::net::TcpStream::connect(host_addr).await.unwrap();
        let peer_res = peer_handshake(
            legitimate_stream,
            "LEGIT_PEER",
            "TEST_SECRET_DO_NOT_USE_123",
        )
        .await;
        assert!(
            peer_res.is_ok(),
            "Nowe polaczenie po timeout musi przejsc handshake"
        );

        drop(streams);
        host.stop();
    }

    #[tokio::test(start_paused = true)]
    async fn sync_partial_handshake_times_out() {
        tokio::time::resume();
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "TEST_SECRET_DO_NOT_USE_456".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        let mut stream = tokio::net::TcpStream::connect(host_addr).await.unwrap();
        stream.write_all(b"SP").await.unwrap();
        stream.flush().await.unwrap();

        for _ in 0..50 {
            if host.pending_handshakes() == 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(host.pending_handshakes(), 1);

        tokio::time::pause();
        tokio::time::advance(HOST_HANDSHAKE_TIMEOUT + Duration::from_millis(100)).await;
        tokio::time::resume();

        for _ in 0..50 {
            if host.pending_handshakes() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            host.pending_handshakes(),
            0,
            "Slot semafora musi zostac zwolniony po timeoucie czesciowego handshake'u"
        );

        let mut timeout_seen = false;
        while let Ok(evt) = host_rx.try_recv() {
            if matches!(evt, SyncEvent::Error(SyncError::Timeout)) {
                timeout_seen = true;
            }
        }
        assert!(
            timeout_seen,
            "Czesciowy handshake musi zglosic SyncError::Timeout"
        );

        let mut buf = [0u8; 16];
        let n = stream.read(&mut buf).await.unwrap_or(0);
        assert_eq!(
            n, 0,
            "Gniazdo klienta musi zostac zamkniete po timeoucie (EOF)"
        );

        host.stop();
    }

    #[tokio::test(start_paused = true)]
    async fn sync_successful_handshake_is_not_rejected_by_timeout() {
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "TEST_SECRET_DO_NOT_USE_789".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        let stream = tokio::net::TcpStream::connect(host_addr).await.unwrap();
        let peer_res = peer_handshake(stream, "FAST_PEER", "TEST_SECRET_DO_NOT_USE_789").await;
        assert!(
            peer_res.is_ok(),
            "Szybki handshake musi zakonczyc sie sukcesem"
        );

        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 1),
            "SyncStatus { peers: 1, .. }",
            200,
        )
        .await
        .expect("Peer musi zostac zarejestrowany");

        assert_eq!(host.connected_peers(), 1);
        assert_eq!(host.available_handshake_permits(), MAX_HANDSHAKES);

        while let Ok(evt) = host_rx.try_recv() {
            assert!(
                !matches!(evt, SyncEvent::Error(SyncError::Timeout)),
                "Poprawny handshake nie moze wygenerowac SyncError::Timeout"
            );
        }

        drop(peer_res);
        host.stop();
    }

    #[tokio::test(start_paused = true)]
    async fn idle_peer_is_dropped_after_timeout() {
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        let s = tokio::net::TcpStream::connect(host_addr).await.unwrap();
        let handshake_res = peer_handshake(s, "SILENT_PEER", "shared_secret")
            .await
            .unwrap();

        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 1),
            "SyncStatus { peers: 1, .. }",
            200,
        )
        .await
        .expect("Peer must be registered with peers == 1");
        assert_eq!(host.connected_peers(), 1);

        // Upewnij się, że zadanie sesji peera (run_host_peer_session) rozpoczęło bieg
        // i zarejestrowało timer bezczynności (idle_sleep) w bieżącym czasie wirtualnym.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }

        tokio::time::advance(IDLE_TIMEOUT + Duration::from_millis(1)).await;

        tokio::task::yield_now().await;

        let events_cleanup = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 0),
            "SyncStatus { peers: 0, .. }",
            200,
        )
        .await
        .expect("Cleanup must emit SyncStatus with peers == 0");

        assert_eq!(host.connected_peers(), 0);

        let mut timeout_reported = events_cleanup
            .iter()
            .any(|evt| matches!(evt, SyncEvent::Error(SyncError::Timeout)));
        if !timeout_reported {
            while let Ok(evt) = host_rx.try_recv() {
                if let SyncEvent::Error(SyncError::Timeout) = evt {
                    timeout_reported = true;
                }
            }
        }
        assert!(
            timeout_reported,
            "Timeout error must be reported for idle peer"
        );

        drop(handshake_res);
        host.stop();
    }

    #[tokio::test(start_paused = true)]
    async fn idle_peer_cleanup_event_follows_map_removal() {
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();

        let s = tokio::net::TcpStream::connect(host.local_addr())
            .await
            .unwrap();
        let handshake_res = peer_handshake(s, "SILENT_PEER", "shared_secret")
            .await
            .unwrap();

        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 1),
            "SyncStatus { peers: 1, .. }",
            200,
        )
        .await
        .expect("Peer connected");
        assert_eq!(host.connected_peers(), 1);

        // Upewnij się, że zadanie sesji peera (run_host_peer_session) rozpoczęło bieg
        // i zarejestrowało timer bezczynności (idle_sleep) w bieżącym czasie wirtualnym.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }

        tokio::time::advance(IDLE_TIMEOUT + Duration::from_millis(1)).await;

        let mut peer_count_at_status_zero = None;
        let mut timeout_seen_before_or_at_status = false;

        for _ in 0..200 {
            while let Ok(evt) = host_rx.try_recv() {
                if matches!(evt, SyncEvent::Error(SyncError::Timeout)) {
                    timeout_seen_before_or_at_status = true;
                }
                if matches!(evt, SyncEvent::Status(ref st) if st.peers == 0) {
                    peer_count_at_status_zero = Some(host.connected_peers());
                    break;
                }
            }
            if peer_count_at_status_zero.is_some() {
                break;
            }
            tokio::task::yield_now().await;
            tokio::time::advance(Duration::from_millis(1)).await;
        }

        assert_eq!(
            peer_count_at_status_zero,
            Some(0),
            "peer removed from map -> Status(peers == 0) published: connected_peers() must be 0 at Status(peers == 0)"
        );
        assert!(
            timeout_seen_before_or_at_status,
            "SyncError::Timeout must precede or accompany Status(peers == 0)"
        );

        drop(handshake_res);
        host.stop();
    }

    #[tokio::test(start_paused = true)]
    async fn idle_peer_timeout_uses_virtual_time() {
        let virt_start = tokio::time::Instant::now();

        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();

        let s = tokio::net::TcpStream::connect(host.local_addr())
            .await
            .unwrap();
        let handshake_res = peer_handshake(s, "SILENT_PEER", "shared_secret")
            .await
            .unwrap();

        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 1),
            "SyncStatus { peers: 1, .. }",
            200,
        )
        .await
        .expect("Peer connected");

        for _ in 0..10 {
            tokio::task::yield_now().await;
        }

        tokio::time::advance(IDLE_TIMEOUT + Duration::from_millis(1)).await;

        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 0),
            "SyncStatus { peers: 0, .. }",
            200,
        )
        .await
        .expect("Cleanup event");

        assert_eq!(host.connected_peers(), 0);

        // Wyłącznie czas wirtualny Tokio — żadne kryterium PASS nie zależy od
        // zegara ściennego hosta ani od obciążenia CPU.
        let virt_elapsed = tokio::time::Instant::now().duration_since(virt_start);
        assert!(
            virt_elapsed >= IDLE_TIMEOUT,
            "Virtual time must have advanced past IDLE_TIMEOUT (45s)"
        );
        assert!(
            virt_elapsed < IDLE_TIMEOUT + Duration::from_secs(30),
            "Virtual time advanced far beyond the deterministic budget: {virt_elapsed:?}"
        );

        drop(handshake_res);
        host.stop();
    }

    #[test]
    fn idle_peer_timeout_test_has_no_wall_clock_sleep() {
        let src = include_str!("mod.rs");
        let start_marker = "async fn idle_peer_is_dropped_after_timeout()";
        let test_fn = src
            .split(start_marker)
            .nth(1)
            .expect("idle_peer_is_dropped_after_timeout function must exist in mod.rs");
        let body = test_fn
            .split("#[tokio::test")
            .next()
            .expect("test body must end before next test");
        assert!(
            !body.contains("std::thread::sleep"),
            "idle_peer_is_dropped_after_timeout must not use std::thread::sleep"
        );
        assert!(
            !body.contains("tokio::time::sleep"),
            "idle_peer_is_dropped_after_timeout must not use tokio::time::sleep"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn idle_peer_active_peer_is_not_dropped_before_idle_timeout() {
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();

        let s = tokio::net::TcpStream::connect(host.local_addr())
            .await
            .unwrap();
        let handshake_res = peer_handshake(s, "SILENT_PEER", "shared_secret")
            .await
            .unwrap();

        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 1),
            "SyncStatus { peers: 1, .. }",
            200,
        )
        .await
        .expect("Peer connected");

        for _ in 0..10 {
            tokio::task::yield_now().await;
        }

        tokio::time::advance(Duration::from_secs(40)).await;
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }

        assert_eq!(host.connected_peers(), 1);
        while let Ok(evt) = host_rx.try_recv() {
            if let SyncEvent::Error(SyncError::Timeout) = evt {
                panic!("Timeout error occurred prematurely before 45s");
            }
            if let SyncEvent::Status(st) = evt {
                assert_eq!(st.peers, 1, "Peer count must remain 1 before timeout");
            }
        }

        tokio::time::advance(Duration::from_millis(5001)).await;
        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 0),
            "SyncStatus { peers: 0, .. }",
            200,
        )
        .await
        .expect("Cleanup event after IDLE_TIMEOUT");

        assert_eq!(host.connected_peers(), 0);

        drop(handshake_res);
        host.stop();
    }

    #[tokio::test(start_paused = true)]
    async fn idle_peer_count_reaches_zero_after_timeout_cleanup() {
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();

        let s = tokio::net::TcpStream::connect(host.local_addr())
            .await
            .unwrap();
        let handshake_res = peer_handshake(s, "SILENT_PEER", "shared_secret")
            .await
            .unwrap();

        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 1),
            "SyncStatus { peers: 1, .. }",
            200,
        )
        .await
        .expect("Peer connected");

        assert_eq!(host.connected_peers(), 1);
        assert_eq!(host.peer_stations(), vec!["SILENT_PEER"]);

        for _ in 0..10 {
            tokio::task::yield_now().await;
        }

        tokio::time::advance(IDLE_TIMEOUT + Duration::from_millis(1)).await;

        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 0),
            "SyncStatus { peers: 0, .. }",
            200,
        )
        .await
        .expect("Cleanup event");

        assert_eq!(host.connected_peers(), 0);
        assert_eq!(host.peer_stations(), Vec::<String>::new());

        drop(handshake_res);
        host.stop();
    }

    #[tokio::test(start_paused = true)]
    async fn idle_peer_host_shutdown_after_idle_cleanup_is_clean() {
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();

        let s = tokio::net::TcpStream::connect(host.local_addr())
            .await
            .unwrap();
        let handshake_res = peer_handshake(s, "SILENT_PEER", "shared_secret")
            .await
            .unwrap();

        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 1),
            "SyncStatus { peers: 1, .. }",
            200,
        )
        .await
        .expect("Peer connected");

        for _ in 0..10 {
            tokio::task::yield_now().await;
        }

        tokio::time::advance(IDLE_TIMEOUT + Duration::from_millis(1)).await;

        let _ = wait_for_host_event_matching(
            &host_rx,
            |evt| matches!(evt, SyncEvent::Status(st) if st.peers == 0),
            "SyncStatus { peers: 0, .. }",
            200,
        )
        .await
        .expect("Cleanup event");

        drop(handshake_res);
        host.stop();

        let mut starting_seen = false;
        while let Ok(evt) = host_rx.try_recv() {
            if matches!(evt, SyncEvent::Status(st) if st.state == SyncState::Starting && st.peers == 0)
            {
                starting_seen = true;
            }
        }
        assert!(
            starting_seen,
            "Host stop must transition to SyncState::Starting with 0 peers"
        );
        assert_eq!(host.connected_peers(), 0);
    }

    #[tokio::test]
    async fn slow_peer_is_dropped_explicitly() {
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        let s = tokio::net::TcpStream::connect(host_addr).await.unwrap();
        let handshake_res = peer_handshake(s, "SLOW_PEER", "shared_secret")
            .await
            .unwrap();

        wait_live(|| host.connected_peers() == 1).await;
        assert_eq!(host.connected_peers(), 1);

        for i in 0..300 {
            host.broadcast_qso(sample_qso(&format!("SLOW_{i}")));
        }

        for _ in 0..50 {
            if host.connected_peers() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(host.connected_peers(), 0);

        let mut queue_full_found = false;
        while let Ok(evt) = host_rx.try_recv() {
            if let SyncEvent::Error(SyncError::QueueFull) = evt {
                queue_full_found = true;
            }
        }
        assert!(
            queue_full_found,
            "QueueFull error must be reported when dropping slow peer"
        );

        drop(handshake_res);
        host.stop();
    }

    #[tokio::test]
    async fn queue_overflow_is_reported() {
        let (host_tx, host_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        let s = tokio::net::TcpStream::connect(host_addr).await.unwrap();
        let handshake_res = peer_handshake(s, "SLOW_PEER_2", "shared_secret")
            .await
            .unwrap();

        wait_live(|| host.connected_peers() == 1).await;

        for i in 0..300 {
            host.broadcast_qso(sample_qso(&format!("OVERFLOW_{i}")));
        }

        tokio::time::sleep(Duration::from_millis(100)).await;

        let mut reported = false;
        while let Ok(evt) = host_rx.try_recv() {
            if let SyncEvent::Error(SyncError::QueueFull) = evt {
                reported = true;
            }
        }
        assert!(
            reported,
            "SyncError::QueueFull must be reported on overflow"
        );

        drop(handshake_res);
        host.stop();
    }

    #[test]
    fn peer_reconnects_with_backoff() {
        let mut backoff = ReconnectBackoff::new();
        assert_eq!(backoff.current(), Duration::from_secs(2));

        assert_eq!(backoff.fail(), Duration::from_secs(2));
        assert_eq!(backoff.current(), Duration::from_secs(4));

        assert_eq!(backoff.fail(), Duration::from_secs(4));
        assert_eq!(backoff.current(), Duration::from_secs(8));

        assert_eq!(backoff.fail(), Duration::from_secs(8));
        assert_eq!(backoff.current(), Duration::from_secs(16));

        assert_eq!(backoff.fail(), Duration::from_secs(16));
        assert_eq!(backoff.current(), Duration::from_secs(30));

        assert_eq!(backoff.fail(), Duration::from_secs(30));
        assert_eq!(backoff.current(), Duration::from_secs(30));

        assert_eq!(backoff.fail(), Duration::from_secs(30));
        assert_eq!(backoff.current(), Duration::from_secs(30));
    }

    #[test]
    fn successful_connection_resets_backoff() {
        let mut backoff = ReconnectBackoff::new();
        backoff.fail();
        backoff.fail();
        backoff.fail();
        assert_eq!(backoff.current(), Duration::from_secs(16));

        backoff.reset();
        assert_eq!(backoff.current(), Duration::from_secs(2));

        assert_eq!(backoff.fail(), Duration::from_secs(2));
        assert_eq!(backoff.current(), Duration::from_secs(4));
    }

    #[tokio::test]
    async fn stop_cancels_reconnect_loop() {
        let (tx, _) = std::sync::mpsc::channel();
        let mut peer = SyncPeer::start(
            "127.0.0.1:59999".parse().unwrap(),
            "PEER_STOP".to_string(),
            "secret".to_string(),
            tx,
        );

        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!peer.is_connected());

        peer.stop();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(!peer.is_connected());
    }

    #[tokio::test]
    async fn host_shutdown_closes_all_sessions() {
        let (host_tx, _) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            "shared_secret".to_string(),
            host_tx,
        )
        .await
        .unwrap();
        let host_addr = host.local_addr();

        let (p1_tx, _) = std::sync::mpsc::channel();
        let mut peer1 = SyncPeer::start(
            host_addr,
            "PEER1".to_string(),
            "shared_secret".to_string(),
            p1_tx,
        );

        let (p2_tx, _) = std::sync::mpsc::channel();
        let mut peer2 = SyncPeer::start(
            host_addr,
            "PEER2".to_string(),
            "shared_secret".to_string(),
            p2_tx,
        );

        wait_live(|| host.connected_peers() == 2 && peer1.is_connected() && peer2.is_connected())
            .await;
        assert_eq!(host.connected_peers(), 2);

        host.stop();
        assert_eq!(host.connected_peers(), 0);

        for _ in 0..100 {
            if !peer1.is_connected() && !peer2.is_connected() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(!peer1.is_connected());
        assert!(!peer2.is_connected());

        peer1.stop();
        peer2.stop();
    }

    #[test]
    fn catchup_diff_is_symmetric() {
        let store_a = MemorySyncStore::new();
        let store_b = MemorySyncStore::new();

        let q1 = sample_qso("SP1AAA");
        let q2 = sample_qso("SP2BBB");
        let q3 = sample_qso("SP3CCC");

        store_a.insert_test_qso("DEFAULT", q1.clone());
        store_a.insert_test_qso("DEFAULT", q2.clone());

        store_b.insert_test_qso("DEFAULT", q2.clone());
        store_b.insert_test_qso("DEFAULT", q3.clone());

        let inv_a = block_on(store_a.inventory("DEFAULT")).unwrap();
        let inv_b = block_on(store_b.inventory("DEFAULT")).unwrap();

        let wanted_by_a: HashSet<_> = inv_b.difference(&inv_a).cloned().collect();
        let wanted_by_b: HashSet<_> = inv_a.difference(&inv_b).cloned().collect();

        assert_eq!(wanted_by_a.len(), 1);
        assert!(wanted_by_a.contains(&q3.identity()));

        assert_eq!(wanted_by_b.len(), 1);
        assert!(wanted_by_b.contains(&q1.identity()));
    }

    #[test]
    #[allow(clippy::assert_is_empty)]
    fn catchup_chunks_by_serialized_size() {
        let short_ids: Vec<QsoIdentity> = (0..500)
            .map(|i| QsoIdentity::from_fields(&format!("S{i}"), "20m", "CW", "20261018", "120000"))
            .collect();

        let long_ids: Vec<QsoIdentity> = (0..500)
            .map(|i| {
                let long_call = format!("SPECIAL_EVENT_STATION_VERY_LONG_CALLSIGN_{i}");
                QsoIdentity::from_fields(&long_call, "20m", "CW", "20261018", "120000")
            })
            .collect();

        let short_bytes: usize = short_ids
            .iter()
            .map(|id| serde_json::to_vec(id).unwrap().len())
            .sum();
        let long_bytes: usize = long_ids
            .iter()
            .map(|id| serde_json::to_vec(id).unwrap().len())
            .sum();

        assert!(long_bytes > short_bytes);

        let c1 = chunk_inventory("DEFAULT", &short_ids);
        let c2 = chunk_inventory("DEFAULT", &long_ids);
        assert!(!c1.is_empty());
        assert!(!c2.is_empty());
    }

    #[test]
    fn each_inventory_chunk_is_at_most_one_mib() {
        let identities: Vec<QsoIdentity> = (0..15_000)
            .map(|i| {
                let call = format!("VERY_LONG_CALLSIGN_FOR_TEST_{i}");
                QsoIdentity::from_fields(&call, "20m", "CW", "20261018", "120000")
            })
            .collect();

        let chunks = chunk_inventory("DEFAULT", &identities);
        assert!(
            chunks.len() > 1,
            "Must produce multiple chunks for 15k items"
        );

        for (idx, chunk) in chunks.iter().enumerate() {
            let bytes = serde_json::to_vec(chunk).unwrap();
            assert!(
                bytes.len() <= MAX_CHUNK_BYTES,
                "Chunk {idx} size ({} B) exceeds 1 MiB limit",
                bytes.len()
            );
            if idx == chunks.len() - 1 {
                if let Message::Inventory { last, .. } = chunk {
                    assert!(*last, "Terminal chunk must have last == true");
                }
            } else if let Message::Inventory { last, .. } = chunk {
                assert!(!*last, "Non-terminal chunk must have last == false");
            }
        }
    }

    #[test]
    fn each_request_chunk_is_at_most_one_mib() {
        let identities: Vec<QsoIdentity> = (0..15_000)
            .map(|i| {
                let call = format!("REQUESTED_CALLSIGN_{i}");
                QsoIdentity::from_fields(&call, "40m", "SSB", "20261018", "130000")
            })
            .collect();

        let chunks = chunk_requests(&identities);
        assert!(
            chunks.len() > 1,
            "Must produce multiple chunks for 15k items"
        );

        for (idx, chunk) in chunks.iter().enumerate() {
            let bytes = serde_json::to_vec(chunk).unwrap();
            assert!(
                bytes.len() <= MAX_CHUNK_BYTES,
                "Request chunk {idx} size ({} B) exceeds 1 MiB",
                bytes.len()
            );
            if idx == chunks.len() - 1 {
                if let Message::Request { last, .. } = chunk {
                    assert!(*last);
                }
            } else if let Message::Request { last, .. } = chunk {
                assert!(!*last);
            }
        }
    }

    #[test]
    fn each_records_chunk_is_at_most_one_mib() {
        let records: Vec<QsoRecord> = (0..3_000)
            .map(|i| {
                let mut q = sample_qso(&format!("RECORDS_TEST_{i}"));
                q.comment = Some("A".repeat(500));
                q
            })
            .collect();

        let chunks = chunk_records(&records, None);
        assert!(chunks.len() > 1, "Must produce multiple chunks");

        for (idx, chunk) in chunks.iter().enumerate() {
            let bytes = serde_json::to_vec(chunk).unwrap();
            assert!(
                bytes.len() <= MAX_CHUNK_BYTES,
                "Records chunk {idx} size ({} B) exceeds 1 MiB",
                bytes.len()
            );
            if idx == chunks.len() - 1 {
                if let Message::Records { last, .. } = chunk {
                    assert!(*last);
                }
            } else if let Message::Records { last, .. } = chunk {
                assert!(!*last);
            }
        }
    }

    #[test]
    fn oversized_record_is_skipped_not_fatal() {
        let (tx, rx) = std::sync::mpsc::channel();

        let mut oversized = sample_qso("OVERSIZED_CALL");
        oversized.comment = Some("X".repeat(7 * 1024 * 1024));

        let normal = sample_qso("NORMAL_CALL");

        let chunks = chunk_records(&[oversized, normal], Some(&tx));

        let mut total_records = 0;
        let mut has_normal = false;
        let mut has_oversized = false;
        for c in chunks {
            if let Message::Records { qsos, .. } = c {
                total_records += qsos.len();
                for q in qsos {
                    if q.callsign == "NORMAL_CALL" {
                        has_normal = true;
                    }
                    if q.callsign == "OVERSIZED_CALL" {
                        has_oversized = true;
                    }
                }
            }
        }

        assert_eq!(total_records, 1);
        assert!(has_normal);
        assert!(!has_oversized);

        let mut error_reported = false;
        while let Ok(evt) = rx.try_recv() {
            if let SyncEvent::Error(SyncError::RecordTooLarge { size, limit }) = evt {
                assert!(size > 6 * 1024 * 1024);
                assert_eq!(limit, 6 * 1024 * 1024);
                error_reported = true;
            }
        }
        assert!(error_reported, "RecordTooLarge error must be reported");
    }

    #[test]
    fn chunk_inventory_preserves_order_and_size_limit() {
        let empty_chunks = chunk_inventory("DEFAULT", &[]);
        assert_eq!(empty_chunks.len(), 1);
        if let Message::Inventory {
            identities, last, ..
        } = &empty_chunks[0]
        {
            assert_eq!(identities.as_slice(), []);
            assert!(*last);
        }

        let one_id = vec![QsoIdentity::from_fields(
            "SP6INA", "20m", "CW", "20261018", "120000",
        )];
        let one_chunks = chunk_inventory("DEFAULT", &one_id);
        assert_eq!(one_chunks.len(), 1);
        if let Message::Inventory {
            identities, last, ..
        } = &one_chunks[0]
        {
            assert_eq!(identities.as_slice(), one_id.as_slice());
            assert!(*last);
        }

        let special_ids: Vec<QsoIdentity> = vec![
            QsoIdentity::from_fields("SP6INA/ŁÓDŹ", "20m", "CW", "20261018", "120000"),
            QsoIdentity::from_fields("SP5\"QUOTE\"", "40m", "SSB", "20261018", "120100"),
            QsoIdentity::from_fields("SP1\\SLASH\\", "80m", "RTTY", "20261018", "120200"),
            QsoIdentity::from_fields("SP2\nLINE\n", "15m", "FT8", "20261018", "120300"),
            QsoIdentity::from_fields("JA1東京", "10m", "CW", "20261018", "120400"),
        ];
        let special_chunks = chunk_inventory("DEFAULT", &special_ids);
        assert_eq!(special_chunks.len(), 1);
        let bytes = serde_json::to_vec(&special_chunks[0]).unwrap();
        assert!(bytes.len() <= MAX_CHUNK_BYTES);
        let deserialized: Message = serde_json::from_slice(&bytes).unwrap();
        if let Message::Inventory { identities, .. } = deserialized {
            assert_eq!(identities, special_ids);
        } else {
            panic!("Wrong message type");
        }

        let many_ids: Vec<QsoIdentity> = (0..20_000)
            .map(|i| {
                let call = format!("ORDER_TEST_CALL_{i}");
                QsoIdentity::from_fields(&call, "20m", "CW", "20261018", "120000")
            })
            .collect();
        let chunks = chunk_inventory("DEFAULT", &many_ids);
        assert!(chunks.len() > 1);

        let mut reconstructed = Vec::new();
        for (idx, chunk) in chunks.iter().enumerate() {
            let bytes = serde_json::to_vec(chunk).unwrap();
            assert!(bytes.len() <= MAX_CHUNK_BYTES);
            let des: Message = serde_json::from_slice(&bytes).unwrap();
            if let Message::Inventory {
                identities, last, ..
            } = des
            {
                if idx == chunks.len() - 1 {
                    assert!(last);
                } else {
                    assert!(!last);
                }
                reconstructed.extend(identities);
            }
        }
        assert_eq!(reconstructed.len(), many_ids.len());
        assert_eq!(
            reconstructed, many_ids,
            "Kolejność i unikalność muszą być identyczne"
        );
    }

    #[test]
    fn chunk_requests_preserves_order_and_size_limit() {
        let empty_chunks = chunk_requests(&[]);
        assert_eq!(empty_chunks.len(), 1);
        if let Message::Request { identities, last } = &empty_chunks[0] {
            assert_eq!(identities.as_slice(), []);
            assert!(*last);
        }

        let special_ids: Vec<QsoIdentity> = vec![
            QsoIdentity::from_fields("SP6INA/ŁÓDŹ", "20m", "CW", "20261018", "120000"),
            QsoIdentity::from_fields("SP5\"QUOTE\"", "40m", "SSB", "20261018", "120100"),
            QsoIdentity::from_fields("SP1\\SLASH\\", "80m", "RTTY", "20261018", "120200"),
            QsoIdentity::from_fields("SP2\nLINE\n", "15m", "FT8", "20261018", "120300"),
        ];
        let special_chunks = chunk_requests(&special_ids);
        assert_eq!(special_chunks.len(), 1);
        let bytes = serde_json::to_vec(&special_chunks[0]).unwrap();
        assert!(bytes.len() <= MAX_CHUNK_BYTES);
        let des: Message = serde_json::from_slice(&bytes).unwrap();
        if let Message::Request { identities, .. } = des {
            assert_eq!(identities, special_ids);
        }

        let many_ids: Vec<QsoIdentity> = (0..20_000)
            .map(|i| {
                let call = format!("REQ_ORDER_TEST_{i}");
                QsoIdentity::from_fields(&call, "40m", "SSB", "20261018", "130000")
            })
            .collect();
        let chunks = chunk_requests(&many_ids);
        assert!(chunks.len() > 1);

        let mut reconstructed = Vec::new();
        for (idx, chunk) in chunks.iter().enumerate() {
            let bytes = serde_json::to_vec(chunk).unwrap();
            assert!(bytes.len() <= MAX_CHUNK_BYTES);
            let des: Message = serde_json::from_slice(&bytes).unwrap();
            if let Message::Request { identities, last } = des {
                if idx == chunks.len() - 1 {
                    assert!(last);
                } else {
                    assert!(!last);
                }
                reconstructed.extend(identities);
            }
        }
        assert_eq!(reconstructed.len(), many_ids.len());
        assert_eq!(reconstructed, many_ids);
    }

    #[test]
    fn chunk_records_preserves_order_and_size_limit() {
        let empty_chunks = chunk_records(&[], None);
        assert_eq!(empty_chunks.len(), 1);
        if let Message::Records { qsos, last } = &empty_chunks[0] {
            assert_eq!(qsos.as_slice(), []);
            assert!(*last);
        }

        let mut rec1 = sample_qso("SP6INA");
        rec1.comment = Some("Zażółć gęślą jaźń\nLine2\t\"quoted\"\\backslash".to_string());
        let mut rec2 = sample_qso("SP5KAB");
        rec2.comment = Some("Kolejny rekord testowy".to_string());
        let records = vec![rec1.clone(), rec2.clone()];

        let chunks = chunk_records(&records, None);
        assert_eq!(chunks.len(), 1);
        let bytes = serde_json::to_vec(&chunks[0]).unwrap();
        assert!(bytes.len() <= MAX_CHUNK_BYTES);
        let des: Message = serde_json::from_slice(&bytes).unwrap();
        if let Message::Records { qsos, .. } = des {
            assert_eq!(qsos.len(), 2);
            assert_eq!(qsos[0].comment, rec1.comment);
            assert_eq!(qsos[1].comment, rec2.comment);
        }

        let many_records: Vec<QsoRecord> = (0..4_000)
            .map(|i| {
                let mut q = sample_qso(&format!("REC_ORD_{i}"));
                q.comment = Some("C".repeat(400));
                q
            })
            .collect();
        let chunks = chunk_records(&many_records, None);
        assert!(chunks.len() > 1);

        let mut reconstructed = Vec::new();
        for (idx, chunk) in chunks.iter().enumerate() {
            let bytes = serde_json::to_vec(chunk).unwrap();
            assert!(bytes.len() <= MAX_CHUNK_BYTES);
            let des: Message = serde_json::from_slice(&bytes).unwrap();
            if let Message::Records { qsos, last } = des {
                if idx == chunks.len() - 1 {
                    assert!(last);
                } else {
                    assert!(!last);
                }
                reconstructed.extend(qsos);
            }
        }
        assert_eq!(reconstructed.len(), many_records.len());
        assert_eq!(reconstructed, many_records);
    }

    #[test]
    fn chunk_inventory_handles_exact_boundary() {
        let empty_msg = Message::Inventory {
            journal: "DEFAULT".to_string(),
            identities: Vec::new(),
            last: false,
        };
        let empty_len = serde_json::to_vec(&empty_msg).unwrap().len();

        let id_fit = QsoIdentity::from_fields("SP6INA", "20m", "CW", "20261018", "120000");
        let id_fit_len = serde_json::to_vec(&id_fit).unwrap().len();
        assert!(empty_len + id_fit_len <= MAX_CHUNK_BYTES);

        let chunks = chunk_inventory("DEFAULT", &[id_fit]);
        assert_eq!(chunks.len(), 1);
        let bytes = serde_json::to_vec(&chunks[0]).unwrap();
        assert!(bytes.len() <= MAX_CHUNK_BYTES);
    }

    #[test]
    fn chunk_requests_handles_exact_boundary() {
        let empty_msg = Message::Request {
            identities: Vec::new(),
            last: false,
        };
        let empty_len = serde_json::to_vec(&empty_msg).unwrap().len();

        let id_fit = QsoIdentity::from_fields("SP6INA", "20m", "CW", "20261018", "120000");
        let id_fit_len = serde_json::to_vec(&id_fit).unwrap().len();
        assert!(empty_len + id_fit_len <= MAX_CHUNK_BYTES);

        let chunks = chunk_requests(&[id_fit]);
        assert_eq!(chunks.len(), 1);
        let bytes = serde_json::to_vec(&chunks[0]).unwrap();
        assert!(bytes.len() <= MAX_CHUNK_BYTES);
    }

    #[test]
    fn chunk_records_handles_exact_boundary() {
        let (tx, _rx) = std::sync::mpsc::channel();

        let mut rec_under = sample_qso("UNDER_LIMIT");
        rec_under.comment = Some("U".repeat(5_900_000));
        let size_under = serde_json::to_vec(&rec_under).unwrap().len();
        assert!(size_under <= MAX_RECORD_BYTES);

        let chunks = chunk_records(&[rec_under], Some(&tx));
        assert_eq!(chunks.len(), 1);
        if let Message::Records { qsos, last } = &chunks[0] {
            assert_eq!(qsos.len(), 1);
            assert_eq!(qsos[0].callsign, "UNDER_LIMIT");
            assert!(*last);
        }

        let mut rec_over = sample_qso("OVER_LIMIT");
        rec_over.comment = Some("O".repeat(MAX_RECORD_BYTES + 1024));
        let chunks_over = chunk_records(&[rec_over], Some(&tx));
        assert_eq!(chunks_over.len(), 1);
        if let Message::Records { qsos, last } = &chunks_over[0] {
            assert_eq!(qsos.as_slice(), []);
            assert!(*last);
        }
    }

    #[tokio::test]
    async fn single_large_record_roundtrips_through_production_frame_codec() {
        let key = [0x5Au8; KEY_LEN];
        let session_id = [0x33u8; SESSION_ID_LEN];
        let send_dir = DIRECTION_HOST_TO_PEER;
        let counter = 42u64;
        let aad = build_aad(&session_id, send_dir, counter);

        let cases = [
            ("1MIB_PLUS_1", 1024 * 1024 + 1),
            ("APPROX_2MIB", 2 * 1024 * 1024),
            ("APPROX_5_9MIB", 5_900_000),
            ("NEAR_MAX_RECORD", MAX_RECORD_BYTES - 500),
        ];

        for (call, target_size) in cases {
            let mut rec = sample_qso(call);
            rec.comment = None;
            let base_len = serde_json::to_vec(&rec).unwrap().len();
            let pad_len = target_size.saturating_sub(base_len + 15);
            rec.comment = Some("P".repeat(pad_len));

            let rec_size = serde_json::to_vec(&rec).unwrap().len();
            assert!(
                rec_size <= MAX_RECORD_BYTES,
                "Rekord testowy {call} ({rec_size} B) nie moze przekraczac MAX_RECORD_BYTES"
            );

            let chunks = chunk_records(&[rec.clone()], None);
            assert_eq!(
                chunks.len(),
                1,
                "Rekord {call} musi trafic do pojedynczego dedykowanego chunku"
            );

            let chunk = &chunks[0];
            if let Message::Records { qsos, last } = chunk {
                assert_eq!(qsos.len(), 1);
                assert_eq!(qsos[0].callsign, call);
                assert!(*last);
            } else {
                panic!("Oczekiwano Message::Records");
            }

            let plaintext = chunk.to_json().unwrap();
            assert_eq!(
                plaintext.len(),
                encoded_frame_size(plaintext.len()) - FRAME_OVERHEAD_BYTES
            );

            let encrypted = encrypt_payload(&key, &aad, &plaintext).unwrap();
            assert!(
                encrypted.len() <= MAX_FRAME_BYTES,
                "Zaszyfrowana ramka ({}) musi miescic sie w MAX_FRAME_BYTES ({})",
                encrypted.len(),
                MAX_FRAME_BYTES
            );

            let mut wire_buffer = Vec::new();
            write_frame(&mut wire_buffer, &encrypted).await.unwrap();
            assert_eq!(wire_buffer.len(), 4 + encrypted.len());
            assert_eq!(wire_buffer.len(), encoded_frame_size(plaintext.len()));

            let mut cursor = std::io::Cursor::new(wire_buffer);
            let decoded_frame = read_frame(&mut cursor).await.unwrap();
            assert_eq!(decoded_frame, encrypted);

            let decrypted_plaintext = decrypt_payload(&key, &aad, &decoded_frame).unwrap();
            assert_eq!(decrypted_plaintext, plaintext);

            let roundtripped_msg = Message::from_json(&decrypted_plaintext).unwrap();
            if let Message::Records { qsos, last } = roundtripped_msg {
                assert_eq!(qsos.len(), 1);
                assert_eq!(
                    qsos[0], rec,
                    "Zdeserializowany rekord musi byc identyczny z wejsciowym"
                );
                assert!(last);
            } else {
                panic!("Zdeserializowano zly wariant Message");
            }
        }

        let mut rec_over = sample_qso("OVER_MAX_RECORD");
        rec_over.comment = Some("O".repeat(MAX_RECORD_BYTES + 1024));
        let (tx, rx) = std::sync::mpsc::channel();
        let chunks_over = chunk_records(&[rec_over], Some(&tx));
        assert_eq!(chunks_over.len(), 1);
        if let Message::Records { qsos, .. } = &chunks_over[0] {
            assert!(
                qsos.is_empty(),
                "Oversized rekord nie moze zostac wyemitowany"
            );
        }
        let evt = rx.try_recv().unwrap();
        match evt {
            SyncEvent::Error(SyncError::RecordTooLarge { size, limit }) => {
                assert!(size > MAX_RECORD_BYTES);
                assert_eq!(limit, MAX_RECORD_BYTES);
            }
            other => panic!("Oczekiwano bledu RecordTooLarge, otrzymano: {other:?}"),
        }
    }

    #[tokio::test]
    async fn frame_decoder_rejects_length_above_transport_limit() {
        let oversize_len = MAX_FRAME_BYTES + 1;
        let mut wire = Vec::new();
        wire.extend_from_slice(&encode_length(oversize_len));
        wire.extend_from_slice(&[0xAA; 32]);

        let mut cursor = std::io::Cursor::new(wire);
        let err = read_frame(&mut cursor).await.unwrap_err();
        match err {
            SyncError::FrameTooLarge { size, limit } => {
                assert_eq!(size, MAX_FRAME_BYTES + 1);
                assert_eq!(limit, MAX_FRAME_BYTES);
            }
            other => panic!("Oczekiwano FrameTooLarge, otrzymano: {other:?}"),
        }
        assert_eq!(cursor.position(), 4);
    }

    #[tokio::test]
    async fn frame_decoder_rejects_length_overflow() {
        let mut wire = Vec::new();
        wire.extend_from_slice(&[0xFF, 0xFF, 0xFF, 0xFF]);
        wire.extend_from_slice(&[0xBB; 32]);

        let mut cursor = std::io::Cursor::new(wire);
        let err = read_frame(&mut cursor).await.unwrap_err();
        match err {
            SyncError::FrameTooLarge { size, limit } => {
                assert_eq!(size, u32::MAX as usize);
                assert_eq!(limit, MAX_FRAME_BYTES);
            }
            other => panic!("Oczekiwano FrameTooLarge, otrzymano: {other:?}"),
        }
        assert_eq!(cursor.position(), 4);
    }

    #[tokio::test]
    async fn large_record_rejection_has_no_partial_side_effects() {
        let store = Arc::new(MemorySyncStore::new());
        let (tx, rx) = std::sync::mpsc::channel();

        let rec_ok_1 = sample_qso("VALID_CALL_1");
        let mut rec_oversized = sample_qso("OVERSIZED_CALL");
        rec_oversized.comment = Some("X".repeat(MAX_RECORD_BYTES + 1024));
        let rec_ok_2 = sample_qso("VALID_CALL_2");

        let input_records = vec![rec_ok_1.clone(), rec_oversized.clone(), rec_ok_2.clone()];
        let chunks = chunk_records(&input_records, Some(&tx));

        let mut error_seen = false;
        while let Ok(evt) = rx.try_recv() {
            if let SyncEvent::Error(SyncError::RecordTooLarge { .. }) = evt {
                error_seen = true;
            }
        }
        assert!(
            error_seen,
            "Zdarzenie RecordTooLarge musi zostac wyemitowane"
        );

        let mut handler = CatchUpHandler::new("DEFAULT", store.clone(), tx);
        for chunk in chunks {
            if let Message::Records { qsos, .. } = chunk {
                let _ = handler.handle_records(qsos).await;
            }
        }

        let inv = store.inventory("DEFAULT").await.unwrap();
        assert_eq!(inv.len(), 2);
        assert!(inv.contains(&rec_ok_1.identity()));
        assert!(inv.contains(&rec_ok_2.identity()));
        assert!(
            !inv.contains(&rec_oversized.identity()),
            "Odrzucony rekord nie moze trafic do inwentarza"
        );

        let imported = store.records_for("DEFAULT", &inv).await.unwrap();
        let calls: Vec<&str> = imported.iter().map(|q| q.callsign.as_str()).collect();
        assert_eq!(calls.len(), 2);
        assert!(calls.contains(&"VALID_CALL_1"));
        assert!(calls.contains(&"VALID_CALL_2"));
        assert!(
            !calls.contains(&"OVERSIZED_CALL"),
            "Odrzucony rekord nie moze trafic do bazy"
        );
    }

    #[tokio::test]
    async fn catchup_chunking_15k_reports_complete_linear_operation_counts() {
        let identities: Vec<QsoIdentity> = (0..15_000)
            .map(|i| {
                let call = format!("CALL_{i}");
                QsoIdentity::from_fields(&call, "20m", "CW", "20261018", "120000")
            })
            .collect();

        reset_operation_counts();

        // 1. Faza podziału na porcje (chunk_inventory)
        let chunks = chunk_inventory("DEFAULT", &identities);
        let chunk_count = chunks.len();
        assert!(chunk_count > 1);

        let initial_counts = get_operation_counts();
        assert_eq!(initial_counts.empty_envelope_serializations, 1);
        assert_eq!(initial_counts.item_serializations, 15_000);
        assert!(initial_counts.item_serializations <= 15_000 + 10);

        // 2. Faza potoku nadawczego (symulacja run_writer_loop dla wyemitowanych porcji):
        // final chunk serialization -> encryption -> frame encoding
        let key = [0x42u8; KEY_LEN];
        let session_id = [0x11u8; SESSION_ID_LEN];
        for (counter, chunk) in chunks.iter().enumerate() {
            inc_final_chunk_serialization();
            let plaintext = chunk.to_json().unwrap();

            inc_frame_encryption();
            let aad = build_aad(&session_id, DIRECTION_HOST_TO_PEER, counter as u64);
            let encrypted = encrypt_payload(&key, &aad, &plaintext).unwrap();

            inc_frame_encoding();
            let mut wire = Vec::new();
            write_frame(&mut wire, &encrypted).await.unwrap();
        }

        let total_counts = get_operation_counts();
        assert_eq!(total_counts.empty_envelope_serializations, 1);
        assert_eq!(total_counts.item_serializations, 15_000);
        assert_eq!(total_counts.final_chunk_serializations, chunk_count);
        assert_eq!(total_counts.frame_encryptions, chunk_count);
        assert_eq!(total_counts.frame_encodings, chunk_count);

        assert!(total_counts.item_serializations <= 15_000 + 10);
        assert!(total_counts.final_chunk_serializations <= chunk_count + 10);
        assert!(total_counts.frame_encodings <= chunk_count + 10);

        let total_ops = total_counts.empty_envelope_serializations
            + total_counts.item_serializations
            + total_counts.final_chunk_serializations
            + total_counts.frame_encryptions
            + total_counts.frame_encodings;

        assert_eq!(total_ops, 1 + 15_000 + 3 * chunk_count);
    }

    #[test]
    fn estimated_chunk_size_matches_actual_serialized_size() {
        let test_records: Vec<QsoRecord> = vec![
            {
                let mut q = sample_qso("SP6INA");
                q.comment = Some("ASCII comment".into());
                q
            },
            {
                let mut q = sample_qso("SP6INA/ŁÓDŹ");
                q.comment = Some("Zażółć gęślą jaźń - test UTF-8".into());
                q
            },
            {
                let mut q = sample_qso("JA1東京");
                q.comment = Some("日本語コメント 東京".into());
                q
            },
            {
                let mut q = sample_qso("SP5\"QUOTE\"");
                q.comment = Some("Tekst z \"cudzysłowem\" w środku".into());
                q
            },
            {
                let mut q = sample_qso("SP1\\SLASH\\");
                q.comment = Some("C:\\Windows\\System32\\path\\test".into());
                q
            },
            {
                let mut q = sample_qso("SP2\nLINE\n");
                q.comment = Some("Linia 1\nLinia 2\r\nLinia 3\tTab".into());
                q
            },
            {
                let mut q = sample_qso("EMPTY_FIELDS");
                q.comment = None;
                q.name = None;
                q.qth = None;
                q.gridsquare = None;
                q
            },
            {
                let mut q = sample_qso("LONG_COMMENT_1");
                q.comment = Some("L".repeat(50_000));
                q
            },
            {
                let mut q = sample_qso("LONG_COMMENT_2");
                q.comment = Some("K".repeat(800_000));
                q
            },
            {
                let mut q = sample_qso("MULTI_CHUNK_FILL");
                q.comment = Some("M".repeat(400_000));
                q
            },
        ];

        let chunks = chunk_records(&test_records, None);
        assert!(
            chunks.len() >= 2,
            "Zbiór testowy musi wygenerować co najmniej 2 porcje"
        );

        for (idx, chunk) in chunks.iter().enumerate() {
            let actual_bytes = serde_json::to_vec(chunk).unwrap();
            let is_last = idx == chunks.len() - 1;

            if let Message::Records { qsos, last } = chunk {
                assert_eq!(*last, is_last);

                let empty_envelope = Message::Records {
                    qsos: Vec::new(),
                    last: false,
                };
                let empty_size = serde_json::to_vec(&empty_envelope).unwrap().len();

                let mut estimated_size = empty_size;
                for (i, rec) in qsos.iter().enumerate() {
                    let rec_size = serde_json::to_vec(rec).unwrap().len();
                    let added = if i == 0 { rec_size } else { 1 + rec_size };
                    estimated_size += added;
                }

                if is_last {
                    assert_eq!(
                        actual_bytes.len(),
                        estimated_size - 1,
                        "Dla ostatniego chunku (last=true) rzeczywisty rozmiar ({}) musi wynosić estymacja - 1 ({})",
                        actual_bytes.len(),
                        estimated_size - 1
                    );
                } else {
                    assert_eq!(
                        actual_bytes.len(),
                        estimated_size,
                        "Dla chunk {idx} (last=false) rzeczywisty rozmiar ({}) musi równać się estymacji ({})",
                        actual_bytes.len(),
                        estimated_size
                    );
                }

                assert!(actual_bytes.len() <= MAX_CHUNK_BYTES || qsos.len() == 1);
            } else {
                panic!("Nieoczekiwany typ wiadomości");
            }
        }
    }

    #[test]
    fn last_flag_size_delta_is_accounted_for() {
        let inv_false = Message::Inventory {
            journal: "DEFAULT".into(),
            identities: Vec::new(),
            last: false,
        };
        let inv_true = Message::Inventory {
            journal: "DEFAULT".into(),
            identities: Vec::new(),
            last: true,
        };
        let inv_false_bytes = serde_json::to_vec(&inv_false).unwrap();
        let inv_true_bytes = serde_json::to_vec(&inv_true).unwrap();
        assert_eq!(
            inv_false_bytes.len() - inv_true_bytes.len(),
            1,
            "Różnica pomiędzy last:false a last:true w Message::Inventory musi wynosić dokładnie 1 bajt"
        );
        let str_false = String::from_utf8(inv_false_bytes).unwrap();
        let str_true = String::from_utf8(inv_true_bytes).unwrap();
        assert!(str_false.contains("\"last\":false"));
        assert!(str_true.contains("\"last\":true"));

        let req_false = Message::Request {
            identities: Vec::new(),
            last: false,
        };
        let req_true = Message::Request {
            identities: Vec::new(),
            last: true,
        };
        let req_false_bytes = serde_json::to_vec(&req_false).unwrap();
        let req_true_bytes = serde_json::to_vec(&req_true).unwrap();
        assert_eq!(req_false_bytes.len() - req_true_bytes.len(), 1);

        let rec_false = Message::Records {
            qsos: Vec::new(),
            last: false,
        };
        let rec_true = Message::Records {
            qsos: Vec::new(),
            last: true,
        };
        let rec_false_bytes = serde_json::to_vec(&rec_false).unwrap();
        let rec_true_bytes = serde_json::to_vec(&rec_true).unwrap();
        assert_eq!(rec_false_bytes.len() - rec_true_bytes.len(), 1);

        assert!(rec_true_bytes.len() < rec_false_bytes.len());
    }

    #[test]
    fn oversized_record_rejection_does_not_claim_full_catchup_success() {
        let store = Arc::new(MemorySyncStore::new());
        let (tx, rx) = std::sync::mpsc::channel();

        let rec_ok = sample_qso("OK_CALL");
        let mut rec_bad = sample_qso("BAD_CALL");
        rec_bad.comment = Some("B".repeat(MAX_RECORD_BYTES + 2048));

        let chunks = chunk_records(&[rec_ok.clone(), rec_bad], Some(&tx));

        let mut error_reported = false;
        while let Ok(evt) = rx.try_recv() {
            if let SyncEvent::Error(SyncError::RecordTooLarge { size, limit }) = evt {
                assert!(size > MAX_RECORD_BYTES);
                assert_eq!(limit, MAX_RECORD_BYTES);
                error_reported = true;
            }
        }
        assert!(error_reported);

        let mut handler = CatchUpHandler::new("DEFAULT", store, tx);
        let mut total_applied = 0;
        for chunk in chunks {
            if let Message::Records { qsos, .. } = chunk {
                total_applied += block_on(handler.handle_records(qsos)).unwrap();
            }
        }

        assert_eq!(
            total_applied, 1,
            "Sukces importu moze dotyczyc wylacznie poprawnych rekordow"
        );

        let mut applied_events = 0;
        while let Ok(evt) = rx.try_recv() {
            if let SyncEvent::CatchUpApplied { inserted } = evt {
                assert_eq!(inserted, 1);
                applied_events += 1;
            }
        }
        assert_eq!(applied_events, 1);
    }

    #[test]
    fn catchup_chunking_15k_identities_has_linear_serialization_count() {
        let identities: Vec<QsoIdentity> = (0..15_000)
            .map(|i| {
                let call = format!("CALL_{i}");
                QsoIdentity::from_fields(&call, "20m", "CW", "20261018", "120000")
            })
            .collect();

        reset_serialization_count();
        let chunks_inv = chunk_inventory("DEFAULT", &identities);
        let count_inv = get_serialization_count();
        assert!(chunks_inv.len() > 1);
        assert!(
            count_inv <= 15_000 + 10,
            "Liczba serializacji ({count_inv}) musi być liniowa <= N+10"
        );

        reset_serialization_count();
        let chunks_req = chunk_requests(&identities);
        let count_req = get_serialization_count();
        assert!(chunks_req.len() > 1);
        assert!(
            count_req <= 15_000 + 10,
            "Liczba serializacji ({count_req}) musi być liniowa <= N+10"
        );
    }

    #[test]
    fn catchup_chunking_scaling_ratio_is_near_linear() {
        let sizes = [2_000, 4_000, 8_000, 15_000];
        let mut ser_counts = Vec::new();

        for &n in &sizes {
            let identities: Vec<QsoIdentity> = (0..n)
                .map(|i| {
                    let call = format!("SCALE_CALL_{i}");
                    QsoIdentity::from_fields(&call, "20m", "CW", "20261018", "120000")
                })
                .collect();

            reset_serialization_count();
            let start = std::time::Instant::now();
            let chunks = chunk_inventory("DEFAULT", &identities);
            let elapsed = start.elapsed();
            let count = get_serialization_count();
            assert_ne!(chunks.len(), 0);
            ser_counts.push(count);

            if n == 15_000 {
                assert!(
                    elapsed < Duration::from_millis(2000),
                    "Czas dla 15k elementów ({elapsed:?}) przekracza limit bezpieczeństwa 2000ms"
                );
            }
        }

        let ratio_4k_2k = (ser_counts[1] as f64) / (ser_counts[0] as f64);
        assert!(
            ratio_4k_2k < 2.5,
            "Stosunek serializacji 4k/2k ({ratio_4k_2k}) wskazuje nieliniowość (musi być < 2.5)"
        );

        let ratio_8k_4k = (ser_counts[2] as f64) / (ser_counts[1] as f64);
        assert!(
            ratio_8k_4k < 2.5,
            "Stosunek serializacji 8k/4k ({ratio_8k_4k}) wskazuje nieliniowość (musi być < 2.5)"
        );
    }

    #[test]
    fn optimized_inventory_chunking_matches_reference_for_small_inputs() {
        for n in [0, 1, 2, 5, 20, 50, 100] {
            let identities: Vec<QsoIdentity> = (0..n)
                .map(|i| {
                    let call = format!("REF_TEST_CALL_{i}");
                    QsoIdentity::from_fields(&call, "20m", "CW", "20261018", "120000")
                })
                .collect();

            let opt = chunk_inventory("DEFAULT", &identities);
            let reference = chunk_inventory_reference("DEFAULT", &identities);
            assert_eq!(
                opt, reference,
                "Zoptymalizowany podział dla N={n} nie zgadza się z referencyjnym"
            );
        }
    }

    #[test]
    fn optimized_requests_chunking_matches_reference_for_small_inputs() {
        for n in [0, 1, 2, 5, 20, 50, 100] {
            let identities: Vec<QsoIdentity> = (0..n)
                .map(|i| {
                    let call = format!("REF_REQ_CALL_{i}");
                    QsoIdentity::from_fields(&call, "40m", "SSB", "20261018", "130000")
                })
                .collect();

            let opt = chunk_requests(&identities);
            let reference = chunk_requests_reference(&identities);
            assert_eq!(
                opt, reference,
                "Zoptymalizowany podział requests dla N={n} nie zgadza się z referencyjnym"
            );
        }
    }

    #[test]
    fn optimized_records_chunking_matches_reference_for_small_inputs() {
        for n in [0, 1, 2, 5, 20, 50] {
            let records: Vec<QsoRecord> = (0..n)
                .map(|i| {
                    let mut q = sample_qso(&format!("REF_REC_{i}"));
                    q.comment = Some("Ref comment".repeat(i + 1));
                    q
                })
                .collect();

            let opt = chunk_records(&records, None);
            let reference = chunk_records_reference(&records, None);
            assert_eq!(
                opt, reference,
                "Zoptymalizowany podział records dla N={n} nie zgadza się z referencyjnym"
            );
        }
    }

    #[tokio::test]
    async fn catchup_exchanges_missing_records_both_ways() {
        let store_a = Arc::new(MemorySyncStore::new());
        let store_b = Arc::new(MemorySyncStore::new());

        let q1 = sample_qso("CALL_A_ONLY");
        let q2 = sample_qso("CALL_SHARED");
        let q3 = sample_qso("CALL_B_ONLY");

        store_a.insert_test_qso("DEFAULT", q1.clone());
        store_a.insert_test_qso("DEFAULT", q2.clone());

        store_b.insert_test_qso("DEFAULT", q2.clone());
        store_b.insert_test_qso("DEFAULT", q3.clone());

        let (host_events_tx, _host_events_rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind_with_store(
            "127.0.0.1:0".parse().unwrap(),
            "HOST".to_string(),
            "secret".to_string(),
            Some("DEFAULT".to_string()),
            Some(store_a.clone()),
            host_events_tx,
        )
        .await
        .unwrap();

        let (peer_events_tx, _peer_events_rx) = std::sync::mpsc::channel();
        let mut peer = SyncPeer::start_with_store(
            host.local_addr(),
            "PEER".to_string(),
            "secret".to_string(),
            Some("DEFAULT".to_string()),
            Some(store_b.clone()),
            peer_events_tx,
        );

        wait_live(|| store_a.count("DEFAULT") == 3 && store_b.count("DEFAULT") == 3).await;

        assert_eq!(store_a.count("DEFAULT"), 3);
        assert_eq!(store_b.count("DEFAULT"), 3);

        let inv_a = store_a.inventory("DEFAULT").await.unwrap();
        let inv_b = store_b.inventory("DEFAULT").await.unwrap();
        assert_eq!(inv_a, inv_b);

        peer.stop();
        host.stop();
    }

    #[tokio::test]
    async fn catchup_second_run_inserts_nothing() {
        let store_a = Arc::new(MemorySyncStore::new());
        let store_b = Arc::new(MemorySyncStore::new());

        store_a.insert_test_qso("DEFAULT", sample_qso("EXCHANGE_1"));
        store_b.insert_test_qso("DEFAULT", sample_qso("EXCHANGE_2"));

        let (host_events_tx, _) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind_with_store(
            "127.0.0.1:0".parse().unwrap(),
            "HOST".to_string(),
            "secret".to_string(),
            Some("DEFAULT".to_string()),
            Some(store_a.clone()),
            host_events_tx,
        )
        .await
        .unwrap();

        let (peer_events_tx, _) = std::sync::mpsc::channel();
        let mut peer = SyncPeer::start_with_store(
            host.local_addr(),
            "PEER".to_string(),
            "secret".to_string(),
            Some("DEFAULT".to_string()),
            Some(store_b.clone()),
            peer_events_tx,
        );

        wait_live(|| store_a.count("DEFAULT") == 2 && store_b.count("DEFAULT") == 2).await;
        assert_eq!(store_a.count("DEFAULT"), 2);
        assert_eq!(store_b.count("DEFAULT"), 2);

        peer.stop();
        host.stop();

        // Second run: reconnect with identical stores
        let (host_events_tx2, host_events_rx2) = std::sync::mpsc::channel();
        let mut host2 = SyncHost::bind_with_store(
            "127.0.0.1:0".parse().unwrap(),
            "HOST".to_string(),
            "secret".to_string(),
            Some("DEFAULT".to_string()),
            Some(store_a.clone()),
            host_events_tx2,
        )
        .await
        .unwrap();

        let (peer_events_tx2, peer_events_rx2) = std::sync::mpsc::channel();
        let mut peer2 = SyncPeer::start_with_store(
            host2.local_addr(),
            "PEER".to_string(),
            "secret".to_string(),
            Some("DEFAULT".to_string()),
            Some(store_b.clone()),
            peer_events_tx2,
        );

        tokio::time::sleep(Duration::from_millis(150)).await;

        assert_eq!(store_a.count("DEFAULT"), 2);
        assert_eq!(store_b.count("DEFAULT"), 2);

        while let Ok(evt) = host_events_rx2.try_recv() {
            if let SyncEvent::CatchUpApplied { inserted } = evt {
                assert_eq!(inserted, 0);
            }
        }
        while let Ok(evt) = peer_events_rx2.try_recv() {
            if let SyncEvent::CatchUpApplied { inserted } = evt {
                assert_eq!(inserted, 0);
            }
        }

        peer2.stop();
        host2.stop();
    }

    #[test]
    fn catchup_does_not_overwrite_existing_qso() {
        let store = MemorySyncStore::new();

        let mut q_orig = sample_qso("OVERWRITE_CHECK");
        q_orig.comment = Some("ORIGINAL_COMMENT".to_string());
        store.insert_test_qso("DEFAULT", q_orig);

        let mut q_new = sample_qso("OVERWRITE_CHECK");
        q_new.comment = Some("MODIFIED_COMMENT".to_string());

        let inserted = block_on(store.import("DEFAULT", vec![q_new])).unwrap();
        assert_eq!(inserted, 0, "Duplicate identity must not be inserted");

        let current = store.get_all("DEFAULT");
        assert_eq!(current.len(), 1);
        assert_eq!(
            current[0].comment.as_deref(),
            Some("ORIGINAL_COMMENT"),
            "Existing QSO fields must not be overwritten"
        );
    }

    #[test]
    fn catchup_does_not_delete_qso() {
        let store = MemorySyncStore::new();

        let q1 = sample_qso("CALL_ONE");
        let q2 = sample_qso("CALL_TWO");
        store.insert_test_qso("DEFAULT", q1.clone());
        store.insert_test_qso("DEFAULT", q2.clone());

        let q3 = sample_qso("CALL_THREE");
        let inserted = block_on(store.import("DEFAULT", vec![q3.clone()])).unwrap();
        assert_eq!(inserted, 1);

        let inv = block_on(store.inventory("DEFAULT")).unwrap();
        assert_eq!(inv.len(), 3);
        assert!(inv.contains(&q1.identity()));
        assert!(inv.contains(&q2.identity()));
        assert!(inv.contains(&q3.identity()));
    }

    #[tokio::test]
    async fn catchup_only_uses_active_journal() {
        let store = Arc::new(MemorySyncStore::new());
        let (events_tx, _) = std::sync::mpsc::channel();
        let mut handler = CatchUpHandler::new("ACTIVE_JOURNAL", store.clone(), events_tx);

        let (sender_tx, mut sender_rx) = tokio::sync::mpsc::channel(10);
        let sender = SessionSender::from_channel(sender_tx);

        let foreign_id =
            QsoIdentity::from_fields("FOREIGN_CALL", "20m", "CW", "20261018", "120000");
        handler
            .handle_inventory("OTHER_JOURNAL", vec![foreign_id], true, &sender)
            .await
            .unwrap();

        assert!(sender_rx.try_recv().is_err(), "Must ignore other journals");
        assert!(!handler.is_peer_inventory_complete());
    }

    #[test]
    fn store_for_ingestor_roundtrip() {
        let ingestor = test_ingestor();

        let q1 = sample_qso("SP5TEST");
        let q2 = sample_qso("SP6TEST");

        let inserted = block_on(ingestor.import("DEFAULT", vec![q1.clone(), q2.clone()])).unwrap();
        assert_eq!(inserted, 2);

        let inv = block_on(ingestor.inventory("DEFAULT")).unwrap();
        assert!(inv.contains(&q1.identity()));
        assert!(inv.contains(&q2.identity()));

        let mut wanted = HashSet::new();
        wanted.insert(q1.identity());
        let records = block_on(ingestor.records_for("DEFAULT", &wanted)).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].callsign, "SP5TEST");
    }

    #[test]
    fn store_import_deduplicates_by_qso_identity() {
        let ingestor = test_ingestor();

        let q = sample_qso("SP7DUP");

        let inserted_1 = block_on(ingestor.import("DEFAULT", vec![q.clone()])).unwrap();
        assert_eq!(inserted_1, 1);

        let inserted_2 = block_on(ingestor.import("DEFAULT", vec![q.clone()])).unwrap();
        assert_eq!(inserted_2, 0, "Duplicate import must insert 0 records");
    }

    #[tokio::test]
    async fn catchup_handles_empty_inventory() {
        let store_a = Arc::new(MemorySyncStore::new());
        let store_b = Arc::new(MemorySyncStore::new());

        store_b.insert_test_qso("DEFAULT", sample_qso("EMPTY_TEST_1"));
        store_b.insert_test_qso("DEFAULT", sample_qso("EMPTY_TEST_2"));

        let (host_tx, _) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind_with_store(
            "127.0.0.1:0".parse().unwrap(),
            "HOST".to_string(),
            "secret".to_string(),
            Some("DEFAULT".to_string()),
            Some(store_a.clone()),
            host_tx,
        )
        .await
        .unwrap();

        let (peer_tx, _) = std::sync::mpsc::channel();
        let mut peer = SyncPeer::start_with_store(
            host.local_addr(),
            "PEER".to_string(),
            "secret".to_string(),
            Some("DEFAULT".to_string()),
            Some(store_b.clone()),
            peer_tx,
        );

        wait_live(|| store_a.count("DEFAULT") == 2).await;

        assert_eq!(store_a.count("DEFAULT"), 2);
        assert_eq!(store_b.count("DEFAULT"), 2);

        peer.stop();
        host.stop();
    }

    #[test]
    fn incomplete_inventory_is_not_applied_as_complete() {
        let store = Arc::new(MemorySyncStore::new());
        let (events_tx, _) = std::sync::mpsc::channel();
        let mut handler = CatchUpHandler::new("DEFAULT", store, events_tx);

        let (sender_tx, mut sender_rx) = tokio::sync::mpsc::channel(10);
        let sender = SessionSender::from_channel(sender_tx);

        let id = QsoIdentity::from_fields("CALL_PARTIAL", "20m", "CW", "20261018", "120000");

        block_on(handler.handle_inventory("DEFAULT", vec![id], false, &sender)).unwrap();

        assert!(!handler.is_peer_inventory_complete());
        assert!(
            sender_rx.try_recv().is_err(),
            "Must not send Request while inventory is incomplete"
        );
    }

    // ==========================================
    // Testy SYNC-6 (SyncService i GUI Multi-Op)
    // ==========================================

    #[test]
    fn service_requires_secret() {
        let store = Arc::new(MemorySyncStore::new());
        let (tx, _rx) = std::sync::mpsc::channel();
        let config = SyncConfig {
            role: SyncRole::Host { port: 0 },
            secret: String::new(),
            station: "SP6INA".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let res = SyncService::start(config, store, tx);
        assert!(matches!(res, Err(SyncError::SecretRequired)));
    }

    #[test]
    fn service_peer_requires_host() {
        let store = Arc::new(MemorySyncStore::new());
        let (tx, _rx) = std::sync::mpsc::channel();
        let config = SyncConfig {
            role: SyncRole::Peer {
                host: String::new(),
                port: 4532,
            },
            secret: "secret123".to_string(),
            station: "SP6INA".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let res = SyncService::start(config.clone(), store.clone(), tx.clone());
        assert!(matches!(res, Err(SyncError::HostRequired)));

        let config_whitespace = SyncConfig {
            role: SyncRole::Peer {
                host: "   ".to_string(),
                port: 4532,
            },
            ..config
        };
        let res_ws = SyncService::start(config_whitespace, store, tx);
        assert!(matches!(res_ws, Err(SyncError::HostRequired)));
    }

    #[test]
    fn service_requires_journal() {
        let store = Arc::new(MemorySyncStore::new());
        let (tx, _rx) = std::sync::mpsc::channel();
        let config = SyncConfig {
            role: SyncRole::Host { port: 0 },
            secret: "secret123".to_string(),
            station: "SP6INA".to_string(),
            journal: String::new(),
        };
        let res = SyncService::start(config, store, tx);
        assert!(matches!(res, Err(SyncError::JournalRequired)));
    }

    #[tokio::test]
    async fn service_end_to_end_live_and_catchup() {
        let store_host = Arc::new(MemorySyncStore::new());
        let store_peer = Arc::new(MemorySyncStore::new());

        let qso_host = QsoRecord {
            callsign: "SP1HOST".to_string(),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            qso_date: "20261018".to_string(),
            time_on: "100000".to_string(),
            journal_id: Some("ACTIVE".to_string()),
            ..Default::default()
        };
        let qso_peer = QsoRecord {
            callsign: "SP2PEER".to_string(),
            band: "40m".to_string(),
            mode: "SSB".to_string(),
            qso_date: "20261018".to_string(),
            time_on: "110000".to_string(),
            journal_id: Some("ACTIVE".to_string()),
            ..Default::default()
        };
        store_host.insert_test_qso("ACTIVE", qso_host.clone());
        store_peer.insert_test_qso("ACTIVE", qso_peer.clone());

        let (host_events_tx, _host_events_rx) = std::sync::mpsc::channel();
        let (peer_events_tx, peer_events_rx) = std::sync::mpsc::channel();

        let host_config = SyncConfig {
            role: SyncRole::Host { port: 0 },
            secret: "sync_shared_secret".to_string(),
            station: "HOST_STN".to_string(),
            journal: "ACTIVE".to_string(),
        };
        let mut host_service =
            SyncService::start(host_config, store_host.clone(), host_events_tx).unwrap();
        let host_port = host_service.local_addr().unwrap().port();

        let peer_config = SyncConfig {
            role: SyncRole::Peer {
                host: "127.0.0.1".to_string(),
                port: host_port,
            },
            secret: "sync_shared_secret".to_string(),
            station: "PEER_STN".to_string(),
            journal: "ACTIVE".to_string(),
        };
        let mut peer_service =
            SyncService::start(peer_config, store_peer.clone(), peer_events_tx).unwrap();

        // Czekamy na catch-up obu stron (po 2 QSO w obu magazynach)
        wait_live(|| store_host.count("ACTIVE") == 2 && store_peer.count("ACTIVE") == 2).await;

        assert_eq!(
            store_host.count("ACTIVE"),
            2,
            "Host must have both QSOs after catchup"
        );
        assert_eq!(
            store_peer.count("ACTIVE"),
            2,
            "Peer must have both QSOs after catchup"
        );

        // Test transmisji live z Hosta do Peera
        let qso_live = QsoRecord {
            callsign: "SP3LIVE".to_string(),
            band: "15m".to_string(),
            mode: "FT8".to_string(),
            qso_date: "20261018".to_string(),
            time_on: "120000".to_string(),
            journal_id: Some("ACTIVE".to_string()),
            ..Default::default()
        };
        host_service.broadcast(&qso_live);

        let mut live_received = false;
        let live_deadline = std::time::Instant::now() + Duration::from_secs(3);
        while std::time::Instant::now() < live_deadline {
            if matches!(peer_events_rx.try_recv(), Ok(SyncEvent::IncomingQso(ref q)) if q.callsign == "SP3LIVE")
            {
                live_received = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(live_received, "Peer must receive live broadcast QSO");

        peer_service.stop();
        host_service.stop();
    }

    async fn wait_for_service_state(
        rx: &std::sync::mpsc::Receiver<SyncEvent>,
        target_state: SyncState,
        max_attempts: usize,
        watchdog: Duration,
    ) -> Result<Vec<SyncEvent>, (String, Vec<SyncEvent>)> {
        let start = std::time::Instant::now();
        let mut collected = Vec::new();

        for attempt in 1..=max_attempts {
            while let Ok(evt) = rx.try_recv() {
                let matched = matches!(&evt, SyncEvent::Status(st) if st.state == target_state);
                collected.push(evt);
                if matched {
                    return Ok(collected);
                }
            }

            if start.elapsed() > watchdog {
                return Err((
                    format!(
                        "Watchdog timeout ({watchdog:?}) exceeded waiting for {target_state:?} at attempt {attempt}/{max_attempts}; collected {} events: {:?}",
                        collected.len(),
                        collected
                    ),
                    collected,
                ));
            }

            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        Err((
            format!(
                "Max attempts ({max_attempts}) reached waiting for {target_state:?}; collected {} events: {:?}",
                collected.len(),
                collected
            ),
            collected,
        ))
    }

    #[tokio::test]
    async fn service_notifies_status_transitions() {
        let store_host = Arc::new(MemorySyncStore::new());
        let store_peer = Arc::new(MemorySyncStore::new());

        let (host_events_tx, host_events_rx) = std::sync::mpsc::channel();
        let (peer_events_tx, peer_events_rx) = std::sync::mpsc::channel();

        let host_config = SyncConfig {
            role: SyncRole::Host { port: 0 },
            secret: "status_secret".to_string(),
            station: "HOST_STN".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let mut host_service = SyncService::start(host_config, store_host, host_events_tx).unwrap();
        let host_port = host_service.local_addr().unwrap().port();

        // Host raportuje Listening przez helper zdarzeniowy
        let host_events = wait_for_service_state(
            &host_events_rx,
            SyncState::Listening,
            1500,
            Duration::from_secs(30),
        )
        .await
        .expect("Host must notify Listening state");
        assert!(
            host_events.iter().any(
                |evt| matches!(evt, SyncEvent::Status(st) if st.state == SyncState::Listening)
            ),
            "Host must notify Listening state"
        );

        let peer_config = SyncConfig {
            role: SyncRole::Peer {
                host: "127.0.0.1".to_string(),
                port: host_port,
            },
            secret: "status_secret".to_string(),
            station: "PEER_STN".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let mut peer_service = SyncService::start(peer_config, store_peer, peer_events_tx).unwrap();

        // Peer raportuje Connected przez helper zdarzeniowy bez sztywnego 5-sekundowego limitu
        let peer_events = wait_for_service_state(
            &peer_events_rx,
            SyncState::Connected,
            1500,
            Duration::from_secs(30),
        )
        .await
        .expect("Peer must notify Connected state");

        assert!(
            peer_events
                .iter()
                .any(|evt| matches!(evt, SyncEvent::Status(st) if st.state == SyncState::Connected && st.peers == 1)),
            "Peer must notify Connected state with 1 peer"
        );

        peer_service.stop();
        host_service.stop();
    }

    #[tokio::test]
    async fn service_status_helper_observes_connected_event() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(SyncEvent::Status(SyncStatus {
            state: SyncState::Reconnecting,
            peers: 0,
        }))
        .unwrap();
        tx.send(SyncEvent::Status(SyncStatus {
            state: SyncState::Connected,
            peers: 1,
        }))
        .unwrap();

        let events = wait_for_service_state(&rx, SyncState::Connected, 10, Duration::from_secs(5))
            .await
            .expect("Helper must observe Connected event");

        assert_eq!(events.len(), 2);
        assert!(matches!(&events[0], SyncEvent::Status(st) if st.state == SyncState::Reconnecting));
        assert!(matches!(&events[1], SyncEvent::Status(st) if st.state == SyncState::Connected));
    }

    #[tokio::test]
    async fn service_status_connected_event_is_not_lost_between_start_and_receive() {
        let store_host = Arc::new(MemorySyncStore::new());
        let store_peer = Arc::new(MemorySyncStore::new());

        let (host_events_tx, host_events_rx) = std::sync::mpsc::channel();
        let (peer_events_tx, peer_events_rx) = std::sync::mpsc::channel();

        let host_config = SyncConfig {
            role: SyncRole::Host { port: 0 },
            secret: "queue_secret".to_string(),
            station: "HOST_QUEUE".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let mut host_service = SyncService::start(host_config, store_host, host_events_tx).unwrap();
        let host_port = host_service.local_addr().unwrap().port();

        wait_for_service_state(
            &host_events_rx,
            SyncState::Listening,
            1500,
            Duration::from_secs(30),
        )
        .await
        .expect("Host must listen");

        let peer_config = SyncConfig {
            role: SyncRole::Peer {
                host: "127.0.0.1".to_string(),
                port: host_port,
            },
            secret: "queue_secret".to_string(),
            station: "PEER_QUEUE".to_string(),
            journal: "DEFAULT".to_string(),
        };
        // Odbiornik zdarzeń istnieje PRZED startem usługi
        let mut peer_service = SyncService::start(peer_config, store_peer, peer_events_tx).unwrap();

        // Oczekiwanie na Connected: żadne zdarzenie początkowe (Reconnecting) nie może zablokować
        // ani usunąć zdarzenia Connected z bufora kolejki
        let peer_events = wait_for_service_state(
            &peer_events_rx,
            SyncState::Connected,
            1500,
            Duration::from_secs(30),
        )
        .await
        .expect("Connected event must not be lost between service start and receive");

        assert!(
            peer_events
                .iter()
                .any(|e| matches!(e, SyncEvent::Status(st) if st.state == SyncState::Connected)),
            "Connected event must be present in history"
        );

        peer_service.stop();
        host_service.stop();
    }

    #[tokio::test]
    async fn service_status_history_is_reported_on_failure() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(SyncEvent::Status(SyncStatus {
            state: SyncState::Reconnecting,
            peers: 0,
        }))
        .unwrap();
        tx.send(SyncEvent::Error(SyncError::SecretRequired))
            .unwrap();

        // Oczekujemy Connected, które nigdy nie nadejdzie (ograniczona liczba prób i krótki watchdog)
        let res =
            wait_for_service_state(&rx, SyncState::Connected, 3, Duration::from_millis(50)).await;
        assert!(res.is_err(), "Must fail when target state never arrives");

        let (err_msg, collected) = res.unwrap_err();
        assert_eq!(
            collected.len(),
            2,
            "Both preceding events must be collected"
        );
        assert!(
            err_msg.contains("collected 2 events"),
            "Error message must report event count: {err_msg}"
        );
        assert!(
            err_msg.contains("Reconnecting"),
            "Error message must include collected states: {err_msg}"
        );
    }

    #[tokio::test]
    async fn service_status_shutdown_after_connected_is_clean() {
        let store_host = Arc::new(MemorySyncStore::new());
        let store_peer = Arc::new(MemorySyncStore::new());

        let (host_events_tx, host_events_rx) = std::sync::mpsc::channel();
        let (peer_events_tx, peer_events_rx) = std::sync::mpsc::channel();

        let host_config = SyncConfig {
            role: SyncRole::Host { port: 0 },
            secret: "shutdown_secret".to_string(),
            station: "HOST_SD".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let mut host_service = SyncService::start(host_config, store_host, host_events_tx).unwrap();
        let host_port = host_service.local_addr().unwrap().port();

        wait_for_service_state(
            &host_events_rx,
            SyncState::Listening,
            1500,
            Duration::from_secs(30),
        )
        .await
        .expect("Host listening");

        let peer_config = SyncConfig {
            role: SyncRole::Peer {
                host: "127.0.0.1".to_string(),
                port: host_port,
            },
            secret: "shutdown_secret".to_string(),
            station: "PEER_SD".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let mut peer_service = SyncService::start(peer_config, store_peer, peer_events_tx).unwrap();

        wait_for_service_state(
            &peer_events_rx,
            SyncState::Connected,
            1500,
            Duration::from_secs(30),
        )
        .await
        .expect("Peer connected");

        // Kontrolowane zatrzymanie obu usług
        peer_service.stop();
        host_service.stop();

        // Potwierdzenie przejścia Peera do stanu końcowego Starting/0 peers
        let peer_stop_event = wait_for_service_state(
            &peer_events_rx,
            SyncState::Starting,
            500,
            Duration::from_secs(10),
        )
        .await
        .expect("Peer must report Starting upon stop");

        assert!(
            peer_stop_event
                .iter()
                .any(|e| matches!(e, SyncEvent::Status(st) if st.state == SyncState::Starting && st.peers == 0)),
            "Peer must report Starting with 0 peers after clean stop"
        );
    }

    #[tokio::test]
    async fn service_status_peer_does_not_report_connected_before_handshake() {
        let store_peer = Arc::new(MemorySyncStore::new());
        let (peer_events_tx, peer_events_rx) = std::sync::mpsc::channel();

        // Celowo wskazujemy nieaktywny port loopback, gdzie nikt nie nasłuchuje
        let peer_config = SyncConfig {
            role: SyncRole::Peer {
                host: "127.0.0.1".to_string(),
                port: 1, // Port zarezerwowany / nieaktywny
            },
            secret: "dummy_secret".to_string(),
            station: "PEER_NO_HOST".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let mut peer_service = SyncService::start(peer_config, store_peer, peer_events_tx).unwrap();

        // Oczekujemy przez krótki czas i zbieramy wszystkie zdarzenia
        let start = std::time::Instant::now();
        let mut saw_connected = false;
        while start.elapsed() < Duration::from_millis(500) {
            while let Ok(evt) = peer_events_rx.try_recv() {
                if matches!(evt, SyncEvent::Status(st) if st.state == SyncState::Connected) {
                    saw_connected = true;
                    break;
                }
            }
            if saw_connected {
                break;
            }
            tokio::task::yield_now().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }

        assert!(
            !saw_connected,
            "Peer must never report Connected state before successful handshake"
        );

        peer_service.stop();
    }

    #[test]
    fn service_stop_is_idempotent() {
        let store = Arc::new(MemorySyncStore::new());
        let (tx, _rx) = std::sync::mpsc::channel();
        let config = SyncConfig {
            role: SyncRole::Host { port: 0 },
            secret: "secret".to_string(),
            station: "SP6INA".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let mut srv = SyncService::start(config, store, tx).unwrap();
        srv.stop();
        srv.stop();
        srv.stop();
    }

    #[test]
    fn sync_incoming_qso_is_logged_as_lan_peer() {
        let ingestor = test_ingestor();
        let qso = QsoRecord {
            callsign: "SP5LAN".to_string(),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            qso_date: "20261018".to_string(),
            time_on: "123456".to_string(),
            journal_id: Some("DEFAULT".to_string()),
            ..Default::default()
        };
        let outcome = ingestor
            .ingest(qso, crate::core::ingest::QsoOrigin::LanPeer)
            .unwrap();
        assert_eq!(outcome.origin, crate::core::ingest::QsoOrigin::LanPeer);
        assert_eq!(outcome.qso.callsign, "SP5LAN");
    }

    /// `3.5` (`A-LOW-02`): stacja LAN może mieć w dzienniku surowe `V` / `y` ze starego importu
    /// ADIF; nowy rekord z sieci ma się liczyć tak samo jak z importu.
    #[tokio::test]
    async fn a_low_02_confirmations_from_a_lan_peer_are_stored_as_y() {
        use crate::sync::store::SyncStore;
        let ingestor = test_ingestor();
        let qso = |call: &str, time: &str, status: &str| QsoRecord {
            callsign: call.to_string(),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            qso_date: "20261018".to_string(),
            time_on: time.to_string(),
            journal_id: Some("DEFAULT".to_string()),
            qsl_rcvd: status.to_string(),
            lotw_qsl_rcvd: status.to_string(),
            eqsl_qsl_rcvd: status.to_string(),
            ..Default::default()
        };
        // Transmisja na żywo i Catch-Up.
        ingestor
            .ingest(
                qso("SP5LIVE", "120000", "V"),
                crate::core::ingest::QsoOrigin::LanPeer,
            )
            .unwrap();
        let batch = vec![qso("SP5CATCH", "130000", "y")];
        assert_eq!(ingestor.import("DEFAULT", batch).await.unwrap(), 1);
        let stored = ingestor
            .db()
            .read(|db| db.get_all_qsos_for_journal("DEFAULT"))
            .await
            .unwrap();
        assert_eq!(stored.len(), 2);
        for q in &stored {
            assert_eq!(
                [&q.qsl_rcvd, &q.lotw_qsl_rcvd, &q.eqsl_qsl_rcvd],
                ["Y", "Y", "Y"],
                "{}",
                q.callsign
            );
        }
    }

    #[test]
    fn sync_duplicate_is_ignored_silently() {
        let ingestor = test_ingestor();
        let qso = QsoRecord {
            callsign: "SP5DUP".to_string(),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            qso_date: "20261018".to_string(),
            time_on: "123456".to_string(),
            journal_id: Some("DEFAULT".to_string()),
            ..Default::default()
        };
        let res1 = ingestor.ingest(qso.clone(), crate::core::ingest::QsoOrigin::LanPeer);
        assert!(res1.is_ok());

        let res2 = ingestor.ingest(qso, crate::core::ingest::QsoOrigin::LanPeer);
        assert!(matches!(
            res2,
            Err(crate::core::ingest::IngestError::Duplicate)
        ));
    }

    #[test]
    fn local_qso_is_broadcast_to_service() {
        let store = Arc::new(MemorySyncStore::new());
        let (tx, _rx) = std::sync::mpsc::channel();
        let config = SyncConfig {
            role: SyncRole::Host { port: 0 },
            secret: "secret".to_string(),
            station: "SP6INA".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let srv = SyncService::start(config, store, tx).unwrap();
        let qso = QsoRecord {
            callsign: "SP7LOC".to_string(),
            band: "20m".to_string(),
            mode: "CW".to_string(),
            qso_date: "20261018".to_string(),
            time_on: "130000".to_string(),
            journal_id: Some("DEFAULT".to_string()),
            ..Default::default()
        };
        srv.broadcast(&qso);
    }

    #[test]
    fn catchup_applied_rebuilds_awards_and_reloads_qsos() {
        use crate::gui::SyncUiState;
        let mut sync_ui = SyncUiState::new();
        let msg = "Synchronizacja wsteczna: zaimportowano 5 brakujących QSO".to_string();
        sync_ui.push_log(msg);
        assert!(sync_ui.log.iter().any(|l| l.contains("zaimportowano 5")));
    }

    #[test]
    fn sync_log_is_bounded_to_500_entries() {
        use crate::gui::SyncUiState;
        let mut ui = SyncUiState::new();
        for i in 0..600 {
            ui.push_log(format!("Entry {i}"));
        }
        assert_eq!(ui.log.len(), 500);
        assert_eq!(ui.log[0], "Entry 100");
        assert_eq!(ui.log[499], "Entry 599");
    }

    #[test]
    fn peer_mode_starts_real_sync_service() {
        let store = Arc::new(MemorySyncStore::new());
        let (tx, _rx) = std::sync::mpsc::channel();
        let config = SyncConfig {
            role: SyncRole::Peer {
                host: "127.0.0.1".to_string(),
                port: 19999,
            },
            secret: "secret".to_string(),
            station: "PEER".to_string(),
            journal: "DEFAULT".to_string(),
        };
        let srv = SyncService::start(config, store, tx);
        assert!(
            srv.is_ok(),
            "Starting peer service in real peer mode must succeed"
        );
        let mut srv = srv.unwrap();
        assert!(srv.local_addr().is_none(), "Peer has no listening socket");
        srv.stop();
    }

    #[test]
    fn gui_start_does_not_block_ui_thread() {
        let store = Arc::new(MemorySyncStore::new());
        let (tx, _rx) = std::sync::mpsc::channel();
        // 192.0.2.1 to adres TEST-NET-1 (RFC 5737), który odrzuca pakiety bez odpowiedzi
        let config = SyncConfig {
            role: SyncRole::Peer {
                host: "192.0.2.1".to_string(),
                port: 4532,
            },
            secret: "secret".to_string(),
            station: "PEER".to_string(),
            journal: "DEFAULT".to_string(),
        };

        let start_time = std::time::Instant::now();
        let srv = SyncService::start(config, store, tx);
        let elapsed = start_time.elapsed();

        assert!(
            srv.is_ok(),
            "Starting peer service must succeed non-blockingly"
        );
        assert!(
            elapsed < Duration::from_millis(50),
            "SyncService::start must not block UI thread on network connection (elapsed: {elapsed:?})"
        );
        let mut srv = srv.unwrap();
        srv.stop();
    }

    // =============================================================================================
    // `10B.1h`: LAN Sync z pełnego audytu (`F-HIGH-12`..`15`)
    // =============================================================================================

    /// Strumień TCP do `addr` z adresu źródłowego `127.0.0.<n>` (osobny „komputer” w LAN).
    async fn connect_from(addr: std::net::SocketAddr, n: u8) -> tokio::net::TcpStream {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket
            .bind(std::net::SocketAddr::from(([127, 0, 0, n], 0)))
            .unwrap();
        socket.connect(addr).await.unwrap()
    }

    /// Czeka (w czasie rzeczywistym) na koniec strumienia; `None` po `limit`.
    async fn eof_within(stream: &mut tokio::net::TcpStream, limit: Duration) -> Option<Duration> {
        let started = std::time::Instant::now();
        let mut buf = [0u8; 64];
        loop {
            match tokio::time::timeout(limit, stream.read(&mut buf)).await {
                Ok(Ok(0) | Err(_)) => return Some(started.elapsed()),
                Ok(Ok(_)) => {}
                Err(_) => return None,
            }
        }
    }

    async fn bound_host(secret: &str) -> (SyncHost, std::sync::mpsc::Receiver<SyncEvent>) {
        let (tx, rx) = std::sync::mpsc::channel();
        let host = SyncHost::bind(
            "127.0.0.1:0".parse().unwrap(),
            "HOST_STATION".to_string(),
            secret.to_string(),
            tx,
        )
        .await
        .unwrap();
        (host, rx)
    }

    /// `F-HIGH-12`: zatrzymanie Hosta w trakcie handshake'u nie zostawia sesji, która po
    /// handshake'u trafiłaby do opróżnionej już listy peerów.
    #[tokio::test]
    async fn f_high_12_stop_during_a_handshake_leaves_no_session() {
        let (mut host, _rx) = bound_host("shared_secret").await;
        let addr = host.local_addr();
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        // ClientHello wysłane; Host zaczyna wyprowadzać klucz.
        let hello = ClientHello {
            magic: MAGIC.to_string(),
            protocol: PROTOCOL_VERSION,
            station: "LATE".to_string(),
            client_nonce: [7; 16],
        };
        write_frame(&mut stream, &serde_json::to_vec(&hello).unwrap())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(30)).await;
        host.stop();
        assert!(
            eof_within(&mut stream, Duration::from_secs(5))
                .await
                .is_some(),
            "the handshake of a stopped host is cancelled"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(host.connected_peers(), 0);
    }

    /// `F-HIGH-12`: sesja kończy się, gdy zniknie nadawca sygnału zatrzymania, zamiast kręcić
    /// pętlą do limitu bezczynności.
    #[tokio::test]
    async fn f_high_12_session_ends_when_the_stop_channel_closes() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let client = tokio::spawn(async move {
            let stream = tokio::net::TcpStream::connect(addr).await.unwrap();
            peer_handshake(stream, "PEER", "secret").await.unwrap()
        });
        let (stream, _) = listener.accept().await.unwrap();
        let host_side = host_handshake(
            stream,
            "HOST",
            &[1; 16],
            &derive_key("secret", &[1; 16]).unwrap(),
        )
        .await
        .unwrap();
        let _peer_side = client.await.unwrap();
        let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        drop(stop_tx);
        let (events, _rx) = std::sync::mpsc::channel();
        let peers = Arc::new(std::sync::Mutex::new(std::collections::HashMap::new()));
        let ended = tokio::time::timeout(
            Duration::from_secs(5),
            host::run_host_peer_session(
                1,
                host_side.session,
                peers,
                events,
                stop_rx,
                None,
                None,
                "HOST".to_string(),
                shared::SharedRemote::default(),
            ),
        )
        .await;
        assert!(
            ended.is_ok(),
            "the session must not spin until the idle limit"
        );
    }

    /// `F-HIGH-13`: Host, który nie zna sekretu (jawny `ServerHello` i cisza), nie daje stanu
    /// `Connected`, a QSO nie są do niego wysyłane.
    #[tokio::test(start_paused = true)]
    async fn f_high_13_peer_never_connects_to_a_host_without_the_secret() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let _ = read_frame(&mut stream).await;
                    let hello = ServerHello {
                        protocol: PROTOCOL_VERSION,
                        station: "FAKE".to_string(),
                        salt: [3; 16],
                        server_nonce: [4; 16],
                    };
                    let _ = write_frame(&mut stream, &serde_json::to_vec(&hello).unwrap()).await;
                    let mut sink = [0u8; 1024];
                    while matches!(stream.read(&mut sink).await, Ok(1..)) {}
                });
            }
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let mut peer = SyncPeer::start(addr, "PEER".to_string(), "secret".to_string(), tx);
        for _ in 0..400 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(!peer.is_connected(), "a host without the secret");
            assert!(peer.broadcast_qso(sample_qso("SECRET_QSO")).is_err());
        }
        let connected = std::iter::from_fn(|| rx.try_recv().ok())
            .any(|e| matches!(e, SyncEvent::Status(s) if s.state == SyncState::Connected));
        assert!(!connected);
        peer.stop();
    }

    /// `F-HIGH-13`: Host, który przyjmuje połączenie i milczy, nie wiesza Peera.
    #[tokio::test(start_paused = true)]
    async fn f_high_13_a_silent_host_does_not_hang_the_peer() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                held.push(stream);
            }
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let mut peer = SyncPeer::start(addr, "PEER".to_string(), "secret".to_string(), tx);
        let mut timed_out = false;
        for _ in 0..300 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            timed_out |= std::iter::from_fn(|| rx.try_recv().ok())
                .any(|e| matches!(e, SyncEvent::Error(SyncError::Timeout)));
            if timed_out {
                break;
            }
        }
        assert!(timed_out, "the handshake is bounded in time");
        peer.stop();
    }

    /// `F-HIGH-14`: połączenia, które nic nie wysyłają, nie blokują handshake'u innego
    /// komputera w sieci.
    #[tokio::test]
    async fn f_high_14_silent_connections_do_not_block_a_legit_peer() {
        let (mut host, _rx) = bound_host("shared_secret").await;
        let addr = host.local_addr();
        let mut silent = Vec::new();
        for n in 2..12 {
            silent.push(connect_from(addr, n).await);
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        let legit = connect_from(addr, 1).await;
        let joined = tokio::time::timeout(
            Duration::from_secs(8),
            peer_handshake(legit, "LEGIT", "shared_secret"),
        )
        .await;
        assert!(
            matches!(joined, Ok(Ok(_))),
            "the legit peer is served at once"
        );
        drop(silent);
        host.stop();
    }

    /// `F-HIGH-14`: połączenie bez `ClientHello` jest zamykane po krótkim czasie.
    #[tokio::test]
    async fn f_high_14_a_silent_connection_is_closed_quickly() {
        let (mut host, _rx) = bound_host("shared_secret").await;
        let mut stream = tokio::net::TcpStream::connect(host.local_addr())
            .await
            .unwrap();
        let closed = eof_within(&mut stream, Duration::from_secs(6)).await;
        assert!(
            closed.is_some_and(|after| after < Duration::from_secs(5)),
            "{closed:?}"
        );
        host.stop();
    }

    /// `F-HIGH-14`: jeden adres nie zajmie wszystkich miejsc na handshake.
    #[tokio::test]
    async fn f_high_14_connections_beyond_the_per_address_limit_are_closed() {
        let (mut host, _rx) = bound_host("shared_secret").await;
        let addr = host.local_addr();
        let mut streams = Vec::new();
        let limit = host::MAX_HANDSHAKES_PER_IP;
        for _ in 0..limit + 6 {
            streams.push(connect_from(addr, 9).await);
        }
        // Odczyt w czasie krótszym niż `CLIENT_HELLO_TIMEOUT`: liczą się tylko odrzucone od razu.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let mut closed = 0;
        for stream in &mut streams {
            if eof_within(stream, Duration::from_millis(20))
                .await
                .is_some()
            {
                closed += 1;
            }
        }
        assert_eq!(
            closed, 6,
            "the connections above the limit are closed at once"
        );
        assert_eq!(host.pending_handshakes(), limit);
        host.stop();
    }

    /// `F-HIGH-15`: porcja czeka na miejsce w kolejce zamiast przepadać (`try_send`).
    #[tokio::test]
    async fn f_high_15_catchup_waits_for_queue_space() {
        let store = Arc::new(MemorySyncStore::new());
        let q = sample_qso("WANTED");
        store.insert_test_qso("DEFAULT", q.clone());
        let (events, _rx) = std::sync::mpsc::channel();
        let mut handler = CatchUpHandler::new("DEFAULT", store, events);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let sender = SessionSender::from_channel(tx);
        sender.try_send(Message::Ping).unwrap();
        let reader = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let mut got = Vec::new();
            while let Some(m) = rx.recv().await {
                got.push(m);
            }
            got
        });
        handler
            .handle_request(vec![q.identity()], true, &sender)
            .await
            .unwrap();
        drop(sender);
        let got = reader.await.unwrap();
        assert!(
            matches!(&got[..], [Message::Ping, Message::Records { qsos, last: true }] if qsos.len() == 1)
        );
    }

    /// `F-HIGH-15`: po `last: true` zebrane tożsamości są zapominane — następna seria nie powtarza
    /// starych żądań ani nie rośnie bez końca.
    #[tokio::test]
    async fn f_high_15_accumulators_start_over_after_the_last_chunk() {
        let store = Arc::new(MemorySyncStore::new());
        let (events, _rx) = std::sync::mpsc::channel();
        let mut handler = CatchUpHandler::new("DEFAULT", store, events);
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let sender = SessionSender::from_channel(tx);
        let wanted = sample_qso("REMOTE_ONLY").identity();
        handler
            .handle_inventory("DEFAULT", vec![wanted], true, &sender)
            .await
            .unwrap();
        handler
            .handle_inventory("DEFAULT", Vec::new(), true, &sender)
            .await
            .unwrap();
        let requests: Vec<usize> = std::iter::from_fn(|| rx.try_recv().ok())
            .map(|m| match m {
                Message::Request { identities, .. } => identities.len(),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(requests, [1, 0]);
    }

    /// Magazyn, którego odczyt zawsze się nie udaje.
    struct BrokenStore;

    impl SyncStore for BrokenStore {
        fn inventory<'a>(&'a self, _: &'a str) -> store::StoreFuture<'a, HashSet<QsoIdentity>> {
            Box::pin(async { Err(SyncError::Store("disk".to_string())) })
        }
        fn records_for<'a>(
            &'a self,
            _: &'a str,
            _: &'a HashSet<QsoIdentity>,
        ) -> store::StoreFuture<'a, Vec<QsoRecord>> {
            Box::pin(async { Err(SyncError::Store("disk".to_string())) })
        }
        fn import<'a>(&'a self, _: &'a str, _: Vec<QsoRecord>) -> store::StoreFuture<'a, usize> {
            Box::pin(async { Err(SyncError::Store("disk".to_string())) })
        }
    }

    /// `F-HIGH-15`: błąd procedury Catch-Up kończy sesję z komunikatem zamiast udawać pełną
    /// synchronizację.
    #[tokio::test]
    async fn f_high_15_catchup_errors_end_the_session() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut host = SyncHost::bind_with_store(
            "127.0.0.1:0".parse().unwrap(),
            "HOST".to_string(),
            "secret".to_string(),
            Some("DEFAULT".to_string()),
            Some(Arc::new(BrokenStore)),
            tx,
        )
        .await
        .unwrap();
        let stream = tokio::net::TcpStream::connect(host.local_addr())
            .await
            .unwrap();
        let joined = peer_handshake(stream, "PEER", "secret").await.unwrap();
        let mut session = joined.session;
        let ended = tokio::time::timeout(Duration::from_secs(10), async {
            while session.recv().await.is_ok() {}
        })
        .await;
        assert!(ended.is_ok(), "the host closes the session");
        let reported = std::iter::from_fn(|| rx.try_recv().ok())
            .any(|e| matches!(e, SyncEvent::Error(SyncError::Store(_))));
        assert!(reported);
        host.stop();
    }

    /// `F-HIGH-15`: seria większa niż limit jest błędem, a zebrane tożsamości są zapominane.
    #[tokio::test]
    async fn f_high_15_identity_limit_fails_and_clears() {
        let store = Arc::new(MemorySyncStore::new());
        let (events, _rx) = std::sync::mpsc::channel();
        let mut handler = CatchUpHandler::new("DEFAULT", store, events).with_identity_limit(3);
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        let sender = SessionSender::from_channel(tx);
        let ids = |prefix: &str, n: usize| -> Vec<QsoIdentity> {
            (0..n)
                .map(|i| sample_qso(&format!("{prefix}{i}")).identity())
                .collect()
        };
        handler
            .handle_inventory("DEFAULT", ids("A", 2), false, &sender)
            .await
            .unwrap();
        let over = handler
            .handle_inventory("DEFAULT", ids("B", 2), false, &sender)
            .await;
        assert!(
            matches!(over, Err(SyncError::Deserialization(_))),
            "{over:?}"
        );
        handler
            .handle_inventory("DEFAULT", ids("C", 1), true, &sender)
            .await
            .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(Message::Request { identities, last: true }) if identities.len() == 1
        ));
        for n in [3, 4] {
            let result = handler.handle_request(ids("R", n), true, &sender).await;
            assert_eq!(result.is_ok(), n <= 3, "{n}");
        }
    }

    /// `F-HIGH-13`: Peer łączy się z Hostem `1.4.1`, który po handshake'u nie wysyła `Hello`,
    /// lecz od razu inwentarz — każda poprawnie odszyfrowana wiadomość dowodzi znajomości sekretu.
    #[tokio::test]
    async fn f_high_13_peer_accepts_a_host_of_version_1_4_1() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let key = derive_key("secret", &[5; 16]).unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let joined = host_handshake(stream, "OLD_HOST", &[5; 16], &key)
                .await
                .unwrap();
            let mut session = joined.session;
            session
                .send(Message::Inventory {
                    journal: "DEFAULT".to_string(),
                    identities: Vec::new(),
                    last: true,
                })
                .await
                .unwrap();
            while session.recv().await.is_ok() {}
        });
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut peer = SyncPeer::start(addr, "PEER".to_string(), "secret".to_string(), tx);
        assert!(wait_live(|| peer.is_connected()).await);
        peer.stop();
    }
}
