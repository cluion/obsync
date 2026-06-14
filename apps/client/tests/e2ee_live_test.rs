//! Live end-to-end test for E2EE against a running obsync server.
//!
//! Ignored by default (needs a real server + network). Run manually:
//!
//! ```sh
//! OBSYNC_TEST_SERVER=http://127.0.0.1:18080 \
//! OBSYNC_TEST_USER=admin OBSYNC_TEST_PASS=testpass123 \
//! OBSYNC_TEST_DATADIR=/tmp/obsync-smoke/data \
//! cargo test --test e2ee_live_test -- --ignored --nocapture
//! ```
//!
//! It verifies the property that matters: with E2EE enabled the bytes the
//! server stores are ciphertext (never the plaintext), and a download decrypts
//! back to the original plaintext.

use obsync::{auth, crypto, db, sync};
use std::fs;

fn env(key: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| panic!("set {key}"))
}

#[tokio::test]
#[ignore]
async fn e2ee_roundtrip_against_live_server() {
    let server = env("OBSYNC_TEST_SERVER");
    let user = env("OBSYNC_TEST_USER");
    let pass = env("OBSYNC_TEST_PASS");
    let datadir = env("OBSYNC_TEST_DATADIR");

    let vault_id = "e2ee-live-vault";
    let rel_path = "secret.md";
    let plaintext = b"# Top Secret\nThe server must never see this line in the clear.\n";

    // Authenticate (the login endpoint registers the device).
    let client = reqwest::Client::new();
    let auth = auth::login(&client, &server, &user, &pass, "e2ee-live-device", "e2ee-live")
        .await
        .expect("login failed");

    // Deterministic in-process key (no keyring involved in the test).
    let master = crypto::MasterKey::from_bytes([7u8; 32]);
    let vk = master.vault_key(vault_id);

    // --- Upload (encrypted) from a temp vault ---
    let up = tempfile::tempdir().unwrap();
    let up_db = db::LocalDb::open(&up.path().join("idx.db")).unwrap();
    let up_vault = up.path().join("vault");
    fs::create_dir_all(&up_vault).unwrap();
    fs::write(up_vault.join(rel_path), plaintext).unwrap();

    sync::upload_single(&up_db, &up_vault, &auth, vault_id, rel_path, Some(&vk))
        .await
        .expect("encrypted upload failed");

    // --- Assert the SERVER stored ciphertext, not plaintext ---
    let stored = fs::read(format!("{datadir}/files/{vault_id}/{rel_path}"))
        .expect("server did not store the file");
    assert_ne!(stored, plaintext, "server stored plaintext — E2EE is broken!");
    assert!(
        crypto::is_encrypted_blob(&stored),
        "server bytes are not an obsync E2EE blob"
    );
    // The plaintext string must not appear anywhere in the stored bytes.
    assert!(
        !stored.windows(plaintext.len()).any(|w| w == plaintext),
        "plaintext leaked into server storage"
    );

    // --- Download into a fresh vault and assert it decrypts to plaintext ---
    let down = tempfile::tempdir().unwrap();
    let down_db = db::LocalDb::open(&down.path().join("idx.db")).unwrap();
    let down_vault = down.path().join("vault");
    fs::create_dir_all(&down_vault).unwrap();

    let meta = sync::ServerFileMeta {
        path: rel_path.to_string(),
        rev_counter: 0, // filled from the response header
        hash: String::new(),
        size: 0,
        mtime: 0,
    };
    sync::download_file(&down_db, &down_vault, &client, &auth, vault_id, &meta, Some(&vk))
        .await
        .expect("encrypted download failed");

    let got = fs::read(down_vault.join(rel_path)).expect("downloaded file missing");
    assert_eq!(got, plaintext, "decrypted content does not match original");

    // --- A wrong key must fail to decrypt the same blob ---
    let wrong_vk = crypto::MasterKey::from_bytes([9u8; 32]).vault_key(vault_id);
    let down2 = tempfile::tempdir().unwrap();
    let down2_db = db::LocalDb::open(&down2.path().join("idx.db")).unwrap();
    let down2_vault = down2.path().join("vault");
    fs::create_dir_all(&down2_vault).unwrap();
    let res = sync::download_file(
        &down2_db,
        &down2_vault,
        &client,
        &auth,
        vault_id,
        &meta,
        Some(&wrong_vk),
    )
    .await;
    assert!(res.is_err(), "decryption with the wrong key should fail");

    println!("E2EE live roundtrip OK: server stored {} ciphertext bytes; decrypt verified; wrong key rejected.", stored.len());
}
