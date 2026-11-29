//! Resolve approved read adapters and deliver the records pack's ordered projections.
use super::{
    action::{Adapter, Output},
    fetch,
};
use anyhow::ensure;
use jeeves_capabilities::records_pack::collection;
pub(super) const ADAPTER: Adapter = Adapter {
    kind: "records.collect",
    label: "Combine filtered records from approved reads",
    uses_model: false,
    initial_tools: 0,
    check_source: None,
    schema: jeeves_capabilities::records_pack::schema,
    describe: jeeves_capabilities::records_pack::describe,
    preflight: |server, value| {
        for source in &collection(value)?.sources {
            fetch::validate(server, &source.read)?;
        }
        Ok(())
    },
    run: |input, value| {
        Box::pin(async move {
            let config = collection(value)?;
            let tools_used = config.sources.len() as i32;
            ensure!(
                input.budget.tools.is_none_or(|limit| limit >= tools_used),
                "Tool budget does not cover the sources"
            );
            if !input.wake_key.is_empty() {
                jeeves_state::responsibility_runs::record_tools(
                    &input.server.pool,
                    input.wake_key,
                    tools_used,
                )
                .await?;
            }
            let results =
                futures_util::future::join_all(config.sources.iter().map(|source| async {
                    let result = fetch::read(input.server, input.wake_key, &source.read).await?;
                    source.render(&result, input.at)
                }))
                .await;
            let sections = config
                .sources
                .iter()
                .zip(results)
                .map(|(source, result)| {
                    result.map_err(|error| anyhow::anyhow!("{}: {error}", source.label))
                })
                .collect::<anyhow::Result<Vec<_>>>()?;
            Ok(Output {
                body: Some(sections.join("\n\n")),
                tools_used,
            })
        })
    },
};
