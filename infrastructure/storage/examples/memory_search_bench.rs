//! Memory recall latency on the real `Facts::search` / `Episodes::search`, by store size.
//!
//! Run with `cargo run --release -p jeeves-state --example memory_search_bench`.
//! Rows mix English and Chinese sentences so both the trigram path and the CJK bigram
//! `LIKE` path are exercised.

use std::time::{Duration, Instant};

const SUBJECTS: [&str; 6] = ["alex", "阿明", "project-jeeves", "家里", "work", "旅行"];
const ENGLISH: [&str; 5] = [
    "prefers short replies and dislikes long preambles",
    "is allergic to peanuts and avoids satay sauce",
    "deploys the gateway on Fridays after the weekly review",
    "keeps the research notes in the shared drive folder",
    "wants invoices sent before the fifteenth of each month",
];
const CHINESE: [&str; 5] = [
    "对花生过敏，不能吃花生酱和沙爹酱",
    "每周五下午开周会，之后部署网关",
    "喜欢简短的回复，不要长篇开场白",
    "研究笔记放在共享云盘的项目文件夹里",
    "每月十五号之前要把发票发给财务",
];
const QUERIES: [(&str, &str); 4] = [
    ("english hit", "peanut allergy"),
    ("english miss", "quarterly tax filing deadline"),
    ("chinese hit", "阿明能吃花生酱吗"),
    ("chinese miss", "下个季度的报税截止日期是哪天"),
];

async fn seed(pool: &sqlx::SqlitePool, facts: usize) {
    let mut tx = pool.begin().await.expect("seed tx");
    for i in 0..facts {
        let subject = SUBJECTS[i % SUBJECTS.len()];
        let content = if i % 2 == 0 {
            format!("{} (note {i})", ENGLISH[i / 2 % ENGLISH.len()])
        } else {
            format!("{}（记录 {i}）", CHINESE[i / 2 % CHINESE.len()])
        };
        sqlx::query("INSERT INTO facts (subject, content) VALUES (?, ?)")
            .bind(subject)
            .bind(content)
            .execute(&mut *tx)
            .await
            .expect("fact");
        if i % 4 == 0 {
            let summary = if i % 8 == 0 {
                format!("Reviewed the gateway deployment and the weekly notes, item {i}")
            } else {
                format!("和阿明讨论了周会安排和花生过敏的事，第 {i} 条")
            };
            sqlx::query("INSERT INTO episodes (happened_at, summary) VALUES ('2026-11-01', ?)")
                .bind(summary)
                .execute(&mut *tx)
                .await
                .expect("episode");
        }
    }
    tx.commit().await.expect("seed commit");
}

async fn median_ms<F, Fut>(samples: usize, mut work: F) -> f64
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = usize>,
{
    let mut times: Vec<Duration> = Vec::with_capacity(samples);
    for _ in 0..samples {
        let start = Instant::now();
        std::hint::black_box(work().await);
        times.push(start.elapsed());
    }
    times.sort();
    times[samples / 2].as_secs_f64() * 1000.0
}

#[tokio::main]
async fn main() {
    println!("Median ms per call: facts.search(top_k=4) | episodes.search(3)");
    print!("{:>7}", "facts");
    for (label, _) in QUERIES {
        print!(" {label:>22}");
    }
    println!();
    for size in [1_000, 10_000, 50_000] {
        let scratch = tempfile::tempdir().expect("scratch");
        let pool = jeeves_state::open(&scratch.path().join("state.db"))
            .await
            .expect("state.db");
        seed(&pool, size).await;
        let facts = jeeves_state::Facts::new(pool.clone());
        let episodes = jeeves_state::Episodes::new(pool.clone());
        print!("{size:>7}");
        for (_, query) in QUERIES {
            let fact_ms = median_ms(15, || async {
                facts.search(query, 4).await.expect("facts").len()
            })
            .await;
            let episode_ms = median_ms(15, || async {
                episodes.search(query, 3).await.expect("episodes").len()
            })
            .await;
            print!(" {:>22}", format!("{fact_ms:.2} | {episode_ms:.2}"));
        }
        println!();
        pool.close().await;
    }
}
