use std::time::Instant;
use telefiles_core::crypto::{decrypt_all, encrypt_all, generate_key};
use telefiles_core::index::{IndexNode, IndexStore};

/// Deterministic offline performance benchmark test for large folders and TDE1 streaming crypto.
/// Run with: `cargo test --release -p telefiles-core --test perf_bench -- --nocapture`
#[test]
fn bench_large_folder_and_tde1_throughput() {
    // 1. Large folder (10,000 files across nested folders)
    let mut store = IndexStore::new("tg-bench");
    let t0 = Instant::now();
    for i in 0..10_000usize {
        let dir = format!("/Archive/Batch-{}", i % 20);
        let path = format!("{dir}/file_{i:05}.mkv");
        store.upsert(IndexNode::file(
            "tg-bench",
            &path,
            (i as u64 + 1) * 1024,
            1_700_000_000_000 + i as i64,
        ));
    }
    let insert_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = Instant::now();
    let listed = store.list("/Archive/Batch-7");
    let list_ms = t1.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(listed.len(), 500);

    let t2 = Instant::now();
    let found = store.search("0987", 100);
    let search_ms = t2.elapsed().as_secs_f64() * 1000.0;
    assert!(!found.is_empty());

    let t3 = Instant::now();
    let stats = store.stats();
    let stats_ms = t3.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(stats.files, 10_000);

    // 2. Large file (32 MiB) TDE1 AES-256-GCM encryption & decryption
    let size = 32 * 1024 * 1024usize;
    let payload = vec![0x5Au8; size];
    let key = *generate_key();

    let t4 = Instant::now();
    let encrypted = encrypt_all(&key, &payload).unwrap();
    let enc_s = t4.elapsed().as_secs_f64();
    let enc_mbps = (size as f64 / (1024.0 * 1024.0)) / enc_s;

    let t5 = Instant::now();
    let (decrypted, _) = decrypt_all(&[key], &encrypted).unwrap();
    let dec_s = t5.elapsed().as_secs_f64();
    let dec_mbps = (size as f64 / (1024.0 * 1024.0)) / dec_s;
    assert_eq!(decrypted.len(), size);

    println!(
        "PERF_BENCH_INDEX: insert_10k_ms={insert_ms:.2} list_500_ms={list_ms:.3} search_10k_ms={search_ms:.3} stats_10k_ms={stats_ms:.3}"
    );
    println!(
        "PERF_BENCH_TDE1: size_mib=32 enc_mb_s={enc_mbps:.1} dec_mb_s={dec_mbps:.1} enc_ms={:.2} dec_ms={:.2}",
        enc_s * 1000.0,
        dec_s * 1000.0
    );
}
