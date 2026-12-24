//! Transient lookback. The owner samples one authorized surface. The model
//! gets selected changes for reference. Only the current view can be acted on.
use super::model::message;
use jeeves_kernel::Exchange;
use serde_json::Value;
use std::collections::BTreeSet;

const PREFIX_BYTES: usize = 1_500_000;

#[derive(Default)]
pub(super) struct Motion {
    through: Option<u64>,
    scope: Option<String>,
    turns: Vec<Turn>,
}

struct Turn {
    before: usize,
    at: u64,
    preview_times: Vec<u64>,
    evidence: Vec<Exchange<Value>>,
    bytes: usize,
}

pub(super) fn scope(packet: &Value) -> Option<&str> {
    packet["now"].as_u64()?;
    packet["scope"]
        .as_str()
        .filter(|id| !id.is_empty() && id.len() <= 64)
}

impl Motion {
    // The helper grants continuity explicitly, on every observation. The
    // buffer lives for one Agent::run and never enters resumable kernel state.
    pub fn context(
        &mut self,
        prior: &[Exchange<Value>],
        packet: &Value,
        note: &str,
        images: &Value,
    ) -> Vec<Exchange<Value>> {
        let scope = scope(packet);
        let now = packet["now"].as_u64();
        if scope.is_none()
            || self.scope.as_deref() != scope
            || self.through > now
            || self.turns.last().is_some_and(|t| t.before >= prior.len())
        {
            *self = Self::default();
        }
        let mut history = prior.to_vec();
        let (Some(scope), Some(now)) = (scope, now) else {
            history.push(message(note, images));
            return history;
        };
        // An occluded window can lose its video stream. These stills carry
        // receipt times only. Never turn them into a live prefix or reuse
        // their tilted projection as a replacement for a new observation.
        if packet["thumbnail"] == true {
            *self = Self::default();
            let count = images.as_array().map_or(0, Vec::len);
            if let Some((earlier, _)) = self.project(packet, 10usize.saturating_sub(count).min(6)) {
                history.push(earlier);
            }
            history.push(message(note, images));
            return history;
        }
        self.scope = Some(scope.to_owned());
        // Keep a stable prefix between rotations. A sliding eviction on every
        // frame would make all later observations miss the prefix cache.
        if self.turns.len() >= 5 || self.turns.first().is_some_and(|t| now - t.at > 12000) {
            self.turns.clear();
        }
        let previous = self.through;
        let mut turn = self.build_turn(prior.len(), now, packet, note, images);
        let old_bytes = self.turns.iter().map(|t| t.bytes).sum::<usize>();
        if old_bytes > 0 && old_bytes + turn.bytes > PREFIX_BYTES {
            // Some speech anchors and the full view may have been omitted
            // because the previous prefix already contained them. Select
            // again against the empty prefix before discarding that evidence.
            self.turns.clear();
            self.through = previous;
            turn = self.build_turn(prior.len(), now, packet, note, images);
        }
        for old in self.turns.iter().rev() {
            history.splice(old.before..old.before, old.evidence.iter().cloned());
        }
        if turn.bytes <= PREFIX_BYTES {
            history.extend(turn.evidence.iter().cloned());
            self.turns.push(turn);
        } else {
            history.extend(turn.evidence);
        }
        history
    }

    fn build_turn(
        &mut self,
        before: usize,
        now: u64,
        packet: &Value,
        note: &str,
        images: &Value,
    ) -> Turn {
        let mut evidence = Vec::new();
        let count = images.as_array().map_or(0, Vec::len);
        let mut preview_times = Vec::new();
        if let Some((earlier, times)) = self.project(packet, 10usize.saturating_sub(count).min(6)) {
            evidence.push(earlier);
            preview_times = times;
        }
        // An unchanged view carries an id but no pixels. Only the last
        // full observation counts, never a preview inserted before it.
        let previous = self.turns.iter().rev().find_map(|turn| {
            let pixels = &turn.evidence.last()?.reply.state["images"];
            (!pixels.as_array()?.is_empty()).then_some((turn.at, pixels))
        });
        if let Some((stamp, _)) = previous.filter(|(_, p)| count == 1 && *p == images) {
            evidence.push(message(
                &format!(
                    "{note} Unchanged pixels: use the full view at {stamp} ms with this new id."
                ),
                &serde_json::json!([]),
            ));
        } else {
            evidence.push(message(note, images));
        }
        let bytes = evidence
            .iter()
            .flat_map(|e| e.reply.state["images"].as_array())
            .flatten()
            .filter_map(Value::as_str)
            .map(str::len)
            .sum();
        Turn {
            before,
            at: now,
            preview_times,
            evidence,
            bytes,
        }
    }

    fn project(&mut self, packet: &Value, limit: usize) -> Option<(Exchange<Value>, Vec<u64>)> {
        let now = packet["now"].as_u64()?;
        let last = self.through.replace(now);
        let source = packet["frames"].as_array()?;
        if source.is_empty() || source.len() > 128 || limit == 0 {
            return None;
        }
        let mut frames = Vec::new();
        for f in source {
            let time = f["ms"].as_u64()?;
            let image = f["image"].as_str()?;
            if time >= now
                || !image.starts_with("data:image/jpeg;base64,")
                || image.len() > 384 * 1024
                || frames.last().is_some_and(|&(t, _)| t >= time)
            {
                return None;
            }
            if now - time <= 15000 {
                frames.push((time, image));
            }
        }
        let mut chosen = BTreeSet::new();
        // Align deictic references to the speech clock. The previous and
        // next distinct images matter when a speaker changes their mind.
        // A pause can split a speaker's correction into another utterance.
        // Select around both starts, latest first, before uniform sampling.
        let mut anchors = Vec::new();
        for t in packet["onset"].as_u64().into_iter().chain(
            packet["onsets"]
                .as_array()
                .into_iter()
                .flatten()
                .rev()
                .take(5)
                .filter_map(Value::as_u64),
        ) {
            if t <= now && now - t <= 12000 && !anchors.contains(&t) {
                anchors.push(t);
                if anchors.len() == 2 {
                    break;
                }
            }
        }
        for offset in [-1, -2, 0, -3, 1] {
            for &t in &anchors {
                let n = frames.partition_point(|&(ms, _)| ms <= t);
                let Some(i) = n.checked_add_signed(offset) else {
                    continue;
                };
                if chosen.len() < limit
                    && frames.get(i).is_some_and(|&(ms, _)| ms.abs_diff(t) <= 6000)
                {
                    chosen.insert(i);
                }
            }
        }
        // Uniformly sample changes since the previous decision. Preserve
        // endpoints, including the last stable frame before a transition.
        let from = if packet["thumbnail"] == true {
            now.saturating_sub(8000)
        } else {
            last.unwrap_or(now).max(now.saturating_sub(8000))
        };
        let first = frames.partition_point(|&(ms, _)| ms < from);
        let available: Vec<_> = (first..frames.len())
            .filter(|i| !chosen.contains(i))
            .collect();
        let count = (limit - chosen.len()).min(available.len());
        for slot in 0..count {
            let offset = if count == 1 {
                available.len() - 1
            } else {
                slot * (available.len() - 1) / (count - 1)
            };
            chosen.insert(available[offset]);
        }
        // A spoken reference may outlive several inference steps. Reuse the
        // earlier timestamped evidence in this same prefix, including the full
        // screen already sent at the preceding decision time.
        chosen.retain(|&i| {
            let ms = frames[i].0;
            // Identical pixels can recur after a transition. The second
            // occurrence is a new event with a different speech alignment.
            !self
                .turns
                .iter()
                .any(|turn| turn.at == ms || turn.preview_times.contains(&ms))
        });
        if chosen.is_empty() {
            return None;
        }
        let times: Vec<_> = chosen.iter().map(|&i| frames[i].0).collect();
        let pics = chosen
            .into_iter()
            .map(|i| Value::String(frames[i].1.to_owned()))
            .collect();
        let note = if packet["thumbnail"] == true {
            format!(
                "Earlier background thumbnails received at {times:?} ms. No display timestamps. Reference only. Never target thumbnail pixels."
            )
        } else {
            // A caption can be delivered after another transition or even
            // after a later clause. Tie it to the sample clock explicitly.
            // Only refer to changes actually visible in this request, never
            // interpolate an absent picture or treat it as an action target.
            let mut alignment = String::new();
            for onset in anchors.into_iter().rev() {
                let i = frames.partition_point(|&(ms, _)| ms <= onset);
                if let Some(&(at, _)) = i.checked_sub(1).and_then(|j| frames.get(j))
                    && onset - at <= 2000
                    && (times.contains(&at)
                        || self
                            .turns
                            .iter()
                            .any(|t| t.at == at || t.preview_times.contains(&at)))
                {
                    alignment
                        .push_str(&format!(" Speech at {onset} ms follows change at {at} ms."));
                }
            }
            format!(
                "Earlier changes at {times:?} ms in order.{alignment} Reference only. Use the following current view for actions (now {now} ms)."
            )
        };
        Some((message(&note, &Value::Array(pics)), times))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn continuity_reuses_a_matching_prefix_and_rotates_on_revocation() {
        let mut m = Motion::default();
        let light = json!(["data:image/jpeg;base64,a"]);
        let dark = json!(["data:image/jpeg;base64,b"]);
        let mut packet = json!({"scope":"a","now":11,"frames":[]});
        let t1 = m.context(&[], &packet, "first", &light);
        let mut prior = vec![message("click", &json!([]))];
        let t2 = m.context(&prior, &packet, "second", &light);
        assert_eq!(t1[0].reply.state, t2[0].reply.state);
        assert_eq!(t2[1].reply.state, prior[0].reply.state);
        assert_eq!(t2[2].reply.state["images"], json!([]));
        prior.push(message("click", &json!([])));
        packet["scope"] = json!("b");
        let t3 = m.context(&prior, &packet, "third", &dark);
        assert_eq!(t3.len(), 3);
        assert_eq!(t3[2].reply.state["images"], dark);
        prior.push(message("click", &json!([])));
        packet["now"] = json!(13001);
        let t4 = m.context(&prior, &packet, "fourth", &dark);
        assert_eq!(t4.len(), 4);
        assert_eq!(t4[3].reply.state["images"], dark);
        assert_eq!(m.context(&prior, &Value::Null, "paused", &light).len(), 4);
        assert!(m.turns.is_empty());
    }

    #[test]
    fn unchanged_views_reuse_one_full_image_only_until_pixels_change() {
        let mut m = Motion::default();
        let mut prior = vec![];
        let mut packet = json!({"scope":"a","now":11,"frames":[]});
        let light = json!(["data:image/jpeg;base64,a"]);
        let dark = json!(["data:image/jpeg;base64,b"]);
        for (i, pixels) in [&light, &light, &light, &dark, &light, &light]
            .into_iter()
            .enumerate()
        {
            packet["now"] = json!(11 + i);
            let view = m.context(&prior, &packet, "current", pixels);
            let last = &view.last().unwrap().reply.state;
            if i == 1 || i == 2 {
                assert_eq!(last["images"], json!([]));
                assert!(last["content"].as_str().unwrap().contains("11 ms"));
            } else {
                // Never jump back over a different view or a rotation.
                assert_eq!(&last["images"], pixels);
            }
            prior.push(message("wait", &json!([])));
        }
    }

    #[test]
    fn byte_rotation_reselects_spoken_anchors_against_the_new_prefix() {
        let mut m = Motion::default();
        let mut data = sample(5000, Some(2500));
        data["scope"] = json!("a");
        let screen = json!([format!(
            "data:image/jpeg;base64,{}",
            "A".repeat(PREFIX_BYTES / 2)
        )]);
        let _ = m.context(&[], &data, "first", &screen);
        data["now"] = json!(5100);
        let other = json!([format!(
            "data:image/jpeg;base64,{}",
            "B".repeat(PREFIX_BYTES / 2)
        )]);
        let prior = vec![message("wait", &json!([]))];
        let view = m.context(&prior, &data, "next", &other);
        assert_eq!(m.turns.len(), 1);
        assert_eq!(view.len(), 3);
        assert_eq!(view[1].reply.state["images"].as_array().unwrap().len(), 4);
        assert!(view[2].reply.state["images"] == other);
        assert!(view.iter().all(|e| e.reply.state["images"] != screen));
    }

    #[test]
    fn a_spoken_reference_does_not_duplicate_an_already_visible_change() {
        let mut m = Motion::default();
        let image = json!(["data:image/jpeg;base64,screen"]);
        let mut data = sample(5000, Some(2500));
        data["scope"] = json!("session");
        let a = m.context(&[], &data, "now", &image);
        assert_eq!(a.len(), 2);
        let mut data = sample(6000, Some(2500));
        data["scope"] = json!("session");
        let b = m.context(&[message("operation", &json!([]))], &data, "later", &image);
        assert_eq!(b.len(), 4);
        assert_eq!(b[3].reply.state["images"], json!([]));
    }

    fn sample(now: u64, onset: Option<u64>) -> Value {
        let rows: Vec<_> = (1..now / 1000)
            .map(|n| json!({"ms":n*1000,"image":format!("data:image/jpeg;base64,{n}")}))
            .collect();
        json!({"now":now,"onset":onset,"frames":rows})
    }

    #[test]
    fn motion_preserves_onset_changes_and_latest_without_old_authority() {
        let mut m = Motion::default();
        assert!(m.project(&sample(9000, None), 5).is_none());
        let (e, _) = m.project(&sample(14000, Some(5700)), 6).unwrap();
        let state = e.reply.state;
        assert!(
            state["content"]
                .as_str()
                .unwrap()
                .contains("[3000, 4000, 5000, 6000, 7000, 13000]")
        );
        assert_eq!(state["images"].as_array().unwrap().len(), 6);
        assert!(e.reply.calls.is_empty() && e.observations.is_empty());
        assert!(m.project(&sample(14000, None), 6).is_none());
    }

    #[test]
    fn a_correction_keeps_both_anchors_and_a_repeated_picture_has_a_new_time() {
        let mut m = Motion::default();
        let mut data = sample(10000, Some(8500));
        data["onsets"] = json!([3100, 8500]);
        let (context, times) = m.project(&data, 6).unwrap();
        assert_eq!(times, [2000, 3000, 4000, 7000, 8000, 9000]);
        let note = context.reply.state["content"].as_str().unwrap();
        assert!(note.contains("Speech at 3100 ms follows change at 3000 ms."));
        assert!(note.contains("Speech at 8500 ms follows change at 8000 ms."));
        data["scope"] = json!("one");
        let _ = m.context(&[], &data, "initial", &json!(["data:image/jpeg;base64,a"]));
        data["now"] = json!(12000);
        data["frames"]
            .as_array_mut()
            .unwrap()
            .push(json!({"ms":11000,"image":"data:image/jpeg;base64,3"}));
        data["onset"] = json!(11500);
        let (_, times) = m.project(&data, 6).unwrap();
        assert!(times.contains(&11000) && !times.contains(&8000));
    }

    #[test]
    fn occluded_stills_never_authorize_or_replace_the_next_view() {
        let mut m = Motion::default();
        let mut data = sample(11000, None);
        data["scope"] = json!("one");
        let image = json!(["data:image/jpeg;base64,now"]);
        let _ = m.context(&[], &data, "live", &image);
        data["thumbnail"] = json!(true);
        let prior = vec![message("wait", &json!([]))];
        let view = m.context(&prior, &data, "current", &image);
        assert_eq!(view.len(), 3);
        assert!(
            view[1].reply.state["content"]
                .as_str()
                .unwrap()
                .contains("received")
        );
        assert_eq!(view[1].reply.state["images"].as_array().unwrap().len(), 6);
        assert!(view[1].reply.calls.is_empty());
        assert_eq!(view[2].reply.state["images"], image);
        assert!(m.turns.is_empty() && m.scope.is_none());
        data["thumbnail"] = json!(false);
        assert_eq!(m.context(&prior, &data, "fresh", &image).len(), 2);
    }

    #[test]
    fn motion_rejects_other_sources_future_and_stale_frames() {
        let mut m = Motion::default();
        let mut bad = sample(4000, Some(3000));
        bad["frames"][2]["image"] = json!("https://external.invalid/test");
        assert!(m.project(&bad, 3).is_none());
        bad["frames"][2] = bad["frames"][1].clone();
        assert!(m.project(&bad, 3).is_none());
        assert!(m.project(&sample(30000, Some(5000)), 0).is_none());
        let (e, _) = m.project(&sample(31000, Some(5000)), 1).unwrap();
        assert_eq!(
            e.reply.state["images"],
            json!(["data:image/jpeg;base64,30"])
        );
    }
}
