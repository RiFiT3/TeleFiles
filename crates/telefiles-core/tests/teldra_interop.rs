use base64::Engine;
use base64::engine::general_purpose::STANDARD as B64;
use telefiles_core::crypto::{
    KeyScope, decrypt_all, decrypt_caption, open_key_backup_with_variants, parse_key_backup,
};

/// Verifies live cross-runtime compatibility against a payload produced by original
/// Teldra's Node.js `src/cifra.js` (when `/tmp/teldra_interop.json` is present).
#[test]
fn verifies_live_teldra_js_generated_payload() {
    let path = std::path::Path::new("/tmp/teldra_interop.json");
    if !path.exists() {
        eprintln!("Skipping live /tmp/teldra_interop.json check (file not generated)");
        return;
    }
    let raw = std::fs::read_to_string(path).unwrap();
    let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
    let key_bytes = hex::decode(v["key_hex"].as_str().unwrap()).unwrap();
    let key: [u8; 32] = key_bytes.try_into().unwrap();

    // 1. TDE1 encrypted file written by Teldra JS -> decrypted by TeleFiles Rust
    let tde1 = B64.decode(v["tde1_b64"].as_str().unwrap()).unwrap();
    let (plain, used_key) = decrypt_all(&[key], &tde1).unwrap();
    assert_eq!(used_key, key);
    assert_eq!(
        String::from_utf8(plain).unwrap(),
        "Cross-runtime Teldra JS -> TeleFiles Rust verified payload! ção 🚀"
    );

    // 2. tde1: caption encrypted by Teldra JS -> decrypted by TeleFiles Rust
    let caption = v["caption"].as_str().unwrap();
    let json = decrypt_caption(&key, caption).unwrap();
    assert!(json.contains("interop-1"));
    assert!(json.contains("Olá ção.md"));

    // 3. TDKB v2 drive-scoped backup written by Teldra JS -> opened by TeleFiles Rust
    let backup = B64.decode(v["backup_v2_b64"].as_str().unwrap()).unwrap();
    let info = parse_key_backup(&backup).unwrap();
    assert_eq!(info.version, 2);
    assert_eq!(info.scope, KeyScope::Drive);
    assert_eq!(info.hint.as_deref(), Some("rust test"));
    let (recovered, _) = open_key_backup_with_variants(&backup, "TeleFiles Interop 2026!").unwrap();
    assert_eq!(*recovered, key);
}
