//! Contract acceptance runs on the homegrown SQLite implementation. Every future memory
//! backend (pgvector, hosted API…) calls the same `exercise_*` in its own tests — not one
//! line more, not one contract clause missed.

use super::conformance::{exercise_episodic, exercise_semantic};
use super::store::SemanticStore;
use crate::{Episodes, Facts};

use crate::state_tests::temp_db;

#[tokio::test]
async fn sqlite_semantic_store_honours_the_contract() {
    let (_home, facts) = temp_db(Facts::new).await;
    exercise_semantic(&facts)
        .await
        .expect("an in-house implementation must honour its own contract");
}

#[tokio::test]
async fn sqlite_episodic_store_honours_the_contract() {
    let (_home, episodes) = temp_db(Episodes::new).await;
    exercise_episodic(&episodes)
        .await
        .expect("an in-house implementation must honour its own contract");
}

#[tokio::test]
async fn trait_objects_and_inherent_calls_agree() {
    let (_home, facts) = temp_db(Facts::new).await;
    let fact = SemanticStore::add(&facts, "alex", "likes mornings", "user", "user")
        .await
        .unwrap();
    assert_eq!(facts.search("mornings", 4).await.unwrap().len(), 1);
    assert!(SemanticStore::delete(&facts, fact.id).await.unwrap());
}
