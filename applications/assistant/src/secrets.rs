use jeeves_config::models as cfg;
use std::sync::{Arc, Mutex};

pub type Secrets = Arc<Mutex<cfg::SecretStore>>;

pub fn new_secrets() -> Secrets {
    Arc::new(Mutex::new(cfg::SecretStore::auto()))
}
