pub trait PatchFields {
    fn is_empty(&self) -> bool;
    fn merge_newer(&mut self, newer: &Self);
}

impl PatchFields for jeeves_protocol::SettingsPatch {
    /// Not a single field to change.
    ///
    /// Every field counts — an `exec_allow`-only patch that reported "empty" would make
    /// `save_patch` delete `settings.json`, i.e. throw away the very rule that was just
    /// remembered.
    fn is_empty(&self) -> bool {
        let p = self;
        p.max_tokens.is_none()
            && p.history_turns.is_none()
            && p.consolidate_every.is_none()
            && p.retrieval_top_k.is_none()
            && p.exec_allow.is_none()
            && p.write_allow_dirs.is_none()
            && p.model_auto_switch_to_byok.is_none()
            && p.exec_enabled.is_none()
            && p.write_enabled.is_none()
            && p.delegate_enabled.is_none()
    }

    /// Overwrite self with the non-null fields of `newer` — for accumulating patches:
    /// the saved patch is the foundation of the new one, not the other way around.
    fn merge_newer(&mut self, newer: &Self) {
        let p = newer;
        if p.max_tokens.is_some() {
            self.max_tokens = p.max_tokens;
        }
        if p.history_turns.is_some() {
            self.history_turns = p.history_turns;
        }
        if p.consolidate_every.is_some() {
            self.consolidate_every = p.consolidate_every;
        }
        if p.retrieval_top_k.is_some() {
            self.retrieval_top_k = p.retrieval_top_k;
        }
        if p.exec_allow.is_some() {
            self.exec_allow = p.exec_allow.clone();
        }
        if p.write_allow_dirs.is_some() {
            self.write_allow_dirs = p.write_allow_dirs.clone();
        }
        if p.model_auto_switch_to_byok.is_some() {
            self.model_auto_switch_to_byok = p.model_auto_switch_to_byok;
        }
        if p.exec_enabled.is_some() {
            self.exec_enabled = p.exec_enabled;
        }
        if p.write_enabled.is_some() {
            self.write_enabled = p.write_enabled;
        }
        if p.delegate_enabled.is_some() {
            self.delegate_enabled = p.delegate_enabled;
        }
    }
}
