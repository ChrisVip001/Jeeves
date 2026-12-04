//! Idle cost of the memory worker heartbeat and per-turn history loading, on real implementations.
//!
//! Run with `cargo run --release -p jeeves-memory --example memory_worker_bench`.
//! The heartbeat fires every minute even with nothing new to consolidate; this measures the
//! page scans and full-table reads it repeats each time.

use std::time::{Duration, Instant};

const SUBJECTS_PER_100_FACTS: usize = 10;

async fn seed_facts(pool: &sqlx::SqlitePool, facts: usize) {
    let store = jeeves_state::Facts::new(pool.clone());
    let episodes = jeeves_state::Episodes::new(pool.clone());
    let subjects = (facts * SUBJECTS_PER_100_FACTS / 100).max(1);
    for i in 0..facts {
        let content = format!("Fact number {i}: prefers concise replies; 对花生过敏，记录 {i}");
        store
            .add(
                &format!("subject-{}", i % subjects),
                &content,
                "user",
                "fact",
            )
            .await
            .expect("fact");
        if i % 4 == 0 {
            let summary = format!("Discussed the weekly review and deployment, item {i}");
            episodes.add("2026-11-01", &summary).await.expect("episode");
        }
    }
}

async fn seed_chat(pool: &sqlx::SqlitePool, session: &str, turns: usize) {
    let chat = jeeves_state::Chat::new(pool.clone());
    let reply =
        "Here is the summary of what I found in the repository, with the next steps listed. "
            .repeat(12);
    for i in 0..turns {
        let ask = format!("Question {i}: what changed in module {i}?");
        chat.append_exchange(&ask, &reply, session, "bench", None)
            .await
            .expect("chat row");
    }
}

async fn median_ms<F, Fut>(samples: usize, mut work: F) -> f64
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let mut times: Vec<Duration> = Vec::with_capacity(samples);
    for _ in 0..samples {
        let start = Instant::now();
        work().await;
        times.push(start.elapsed());
    }
    times.sort();
    times[samples / 2].as_secs_f64() * 1000.0
}

#[tokio::main]
async fn main() {
    println!("== Idle heartbeat work, nothing new to consolidate (median ms)");
    println!(
        "{:>7} {:>6} {:>16} {:>18} {:>20}",
        "facts", "pages", "reindex pages", "sync edited pages", "read all for digest"
    );
    for facts in [1_000, 5_000, 20_000] {
        let scratch = tempfile::tempdir().expect("scratch");
        let pool = jeeves_state::open(&scratch.path().join("state.db"))
            .await
            .expect("state.db");
        seed_facts(&pool, facts).await;
        let store = jeeves_state::Facts::new(pool.clone());
        let episodes = jeeves_state::Episodes::new(pool.clone());
        let bundle = jeeves_memory::bundle::Bundle::new(scratch.path());
        let report = jeeves_memory::mirror::mirror_facts(&store, &bundle)
            .await
            .expect("mirror");
        let reindex = median_ms(7, || async {
            std::hint::black_box(
                jeeves_memory::mirror::reindex_from_pages(&store, &bundle)
                    .await
                    .expect("reindex"),
            );
        })
        .await;
        let sync = median_ms(7, || async {
            std::hint::black_box(
                jeeves_memory::mirror::sync_edited_pages(&store, &bundle)
                    .await
                    .expect("sync"),
            );
        })
        .await;
        let digest = median_ms(7, || async {
            let all = store.all_by_subject(u32::MAX).await.expect("facts");
            let recent = episodes.recent(u32::MAX).await.expect("episodes");
            std::hint::black_box((all.len(), recent.len()));
        })
        .await;
        println!(
            "{facts:>7} {:>6} {reindex:>16.1} {sync:>18.1} {digest:>20.1}",
            report.written
        );
        pool.close().await;
    }

    println!(
        "\n== Per-turn history load: full session read + token fit over every pair (median ms)"
    );
    println!(
        "{:>7} {:>16} {:>16} {:>18}",
        "turns", "session_history", "turns_that_fit", "fit last 12 only"
    );
    for turns in [100, 1_000, 5_000] {
        let scratch = tempfile::tempdir().expect("scratch");
        let pool = jeeves_state::open(&scratch.path().join("state.db"))
            .await
            .expect("state.db");
        seed_chat(&pool, "bench", turns).await;
        let chat = jeeves_state::Chat::new(pool.clone());
        let pairs = chat.session_history("bench").await.expect("history");
        let read = median_ms(9, || async {
            std::hint::black_box(chat.session_history("bench").await.expect("history").len());
        })
        .await;
        let fit = median_ms(9, || async {
            std::hint::black_box(jeeves_memory::compaction::turns_that_fit(
                &pairs,
                usize::MAX,
            ));
        })
        .await;
        let tail = &pairs[pairs.len().saturating_sub(12)..];
        let fit_tail = median_ms(9, || async {
            std::hint::black_box(jeeves_memory::compaction::turns_that_fit(tail, usize::MAX));
        })
        .await;
        println!("{turns:>7} {read:>16.2} {fit:>16.2} {fit_tail:>18.2}");
        pool.close().await;
    }
}
