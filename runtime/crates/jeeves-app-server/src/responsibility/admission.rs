//! Choose the executor from the typed plan and freeze its inputs in the wake claim transaction.
use super::action;
use anyhow::Result;
use jeeves_protocol::{
    BudgetView, ResponsibilityDelivery as Delivery, ResponsibilityPlan,
    ResponsibilityTrigger as Trigger,
};
use jeeves_state::responsibility_runs::{self, Work};
use sqlx::SqlitePool;

pub(crate) struct Claim {
    pub work: Work,
    pub(super) route: Route,
}

pub(super) enum Route {
    Engine,
    Adapter(ResponsibilityPlan),
    Invalid(String),
}

enum Input {
    Copy,
    Research,
}

struct Binding<'a> {
    input: Input,
    delivery_kind: &'static str,
    recipient: Option<&'a str>,
}

fn binding(plan: &ResponsibilityPlan) -> Option<Binding<'_>> {
    let recurring = match plan.trigger {
        Trigger::Every { .. } | Trigger::Cron { .. } => true,
        Trigger::At { .. } | Trigger::After { .. } => false,
        Trigger::Event { .. } => return None,
    };
    if plan.action.version != 1 {
        return None;
    }
    let (delivery_kind, recipient) = match &plan.delivery {
        Delivery::Feishu { recipient } => ("feishu", Some(recipient.as_str())),
        Delivery::Connector {
            connector,
            recipient,
        } if connector == "feishu" => ("feishu", Some(recipient.as_str())),
        Delivery::Draft => ("draft", None),
        Delivery::Chat => ("chat", None),
        Delivery::Connector { .. } => return None,
    };
    let input = match plan.action.kind.as_str() {
        "reminder" => Input::Copy,
        "verifiedSummary" if recurring && recipient.is_some() => Input::Research,
        _ => return None,
    };
    Some(Binding {
        input,
        delivery_kind,
        recipient,
    })
}

pub(super) fn is_generated_report(plan: &ResponsibilityPlan) -> bool {
    binding(plan).is_some_and(|route| matches!(route.input, Input::Research))
}

struct Frozen<'a> {
    input: String,
    deadline: i64,
    delivery_kind: &'static str,
    recipient: Option<&'a str>,
}

fn freeze<'a>(work: &Work, plan: &'a ResponsibilityPlan, now: i64) -> Result<Option<Frozen<'a>>> {
    let Some(binding) = binding(plan) else {
        return Ok(None);
    };
    let budget: BudgetView = serde_json::from_str(&work.budget_json)?;
    action::validate(plan, &budget)?;
    let input = match binding.input {
        Input::Copy => action::instruction(&plan.action.config)?,
        Input::Research => plan.action.config.to_string(),
    };
    let deadline = budget.wall_ms.map_or(work.expires_ms, |wall| {
        work.expires_ms.min(now.saturating_add(i64::from(wall)))
    });
    Ok(Some(Frozen {
        input,
        deadline,
        delivery_kind: binding.delivery_kind,
        recipient: binding.recipient,
    }))
}

pub(crate) async fn take(pool: &SqlitePool, now: i64) -> Result<Option<Claim>> {
    let mut tx = pool.begin_with("BEGIN IMMEDIATE").await?;
    let Some(work) = responsibility_runs::take_on(&mut tx, now).await? else {
        tx.commit().await?;
        return Ok(None);
    };
    let plan = match &work.plan_json {
        Some(json) => serde_json::from_str(json).map_err(anyhow::Error::from),
        None => action::legacy_digest(&work),
    };
    let route = match plan {
        Ok(plan) => match freeze(&work, &plan, now) {
            Ok(Some(frozen)) => {
                sqlx::query("INSERT INTO periodic_runs(wake_key,input,action_kind,deadline_ms,delivery_kind,recipient) VALUES(?,?,?,?,?,?)")
                .bind(&work.wake_key).bind(frozen.input).bind(&plan.action.kind).bind(frozen.deadline).bind(frozen.delivery_kind).bind(frozen.recipient)
                .execute(&mut *tx).await?;
                Route::Engine
            }
            Ok(None) => Route::Adapter(plan),
            Err(error) => Route::Invalid(error.to_string()),
        },
        Err(error) => Route::Invalid(error.to_string()),
    };
    tx.commit().await?;
    Ok(Some(Claim { work, route }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_clock_reminders_and_recurring_feishu_reports_enter_the_engine() {
        let triggers = [
            json!({"kind":"at","at":"2098-01-01T00:00:00Z"}),
            json!({"kind":"after","delaySeconds":60}),
            json!({"kind":"every","intervalSeconds":900}),
            json!({"kind":"cron","expression":"0 8 * * *","timeZone":"UTC"}),
            json!({"kind":"event","source":"inbox","eventType":"received"}),
        ];
        for trigger in triggers {
            for delivery in [
                json!({"kind":"chat"}),
                json!({"kind":"draft"}),
                json!({"kind":"feishu","recipient":"alice"}),
                json!({"kind":"connector","connector":"feishu","recipient":"alice"}),
                json!({"kind":"connector","connector":"unknown","recipient":"alice"}),
            ] {
                let clock = trigger["kind"] != "event";
                let recurring = trigger["kind"] == "cron" || trigger["kind"] == "every";
                let supported = delivery["connector"] != "unknown";
                let feishu = delivery["kind"] == "feishu" || delivery["connector"] == "feishu";
                for (kind, expected) in [
                    ("reminder", clock && supported),
                    ("verifiedSummary", recurring && feishu),
                    ("digest", false),
                ] {
                    let plan =
                        serde_json::from_value(json!({"trigger":trigger,"delivery":delivery,
                    "action":{"kind":kind,"version":1,"config":{}}}))
                        .unwrap();
                    assert_eq!(binding(&plan).is_some(), expected, "{plan:?}");
                }
            }
        }
    }
}
