use serde::{Deserialize, Serialize};

use crate::id::{CableId, JackId};

/// A cable connecting two jacks (output → input).
#[derive(Clone, Serialize, Deserialize)]
pub struct Cable {
    pub id: CableId,
    pub from_jack: JackId,
    pub to_jack: JackId,
    pub color_index: usize,
}
