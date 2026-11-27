#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let home = jeeves_config::Settings::from_env().home;
    jeeves_engine_local::command(&home, &std::env::args().skip(1).collect::<Vec<_>>()).await
}
