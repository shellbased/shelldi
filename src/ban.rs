use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ban {
    pub id: u64,
    pub kind: String,
    pub value: String,
    pub reason: Option<String>,
    pub created_at: String,
}
