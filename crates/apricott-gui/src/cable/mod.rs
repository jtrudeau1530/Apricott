pub mod interaction;
pub mod physics;
pub mod plug;
pub mod renderer;
pub mod routing;

pub use apricott_common::cable::Cable;

use apricott_common::id::{CableId, JackId};

#[derive(Default)]
pub enum CableInteraction {
    #[default]
    Idle,
    /// Dragging a new cable out of a jack.
    DraggingNew {
        from_jack: JackId,
        cursor_pos: egui::Pos2,
        color_index: usize,
    },
    /// Moving one end of an existing cable.
    MovingExisting {
        cable_id: CableId,
        /// The end that stays plugged in.
        anchor_jack: JackId,
        /// Kind of jack the moving end needs.
        needs_kind: apricott_common::jack::JackKind,
        cursor_pos: egui::Pos2,
        color_index: usize,
    },
}

impl CableInteraction {
    pub fn is_dragging(&self) -> bool {
        !matches!(self, CableInteraction::Idle)
    }

    pub fn from_jack(&self) -> Option<JackId> {
        match self {
            CableInteraction::Idle => None,
            CableInteraction::DraggingNew { from_jack, .. } => Some(*from_jack),
            CableInteraction::MovingExisting { anchor_jack, .. } => Some(*anchor_jack),
        }
    }

    pub fn color_index(&self) -> Option<usize> {
        match self {
            CableInteraction::Idle => None,
            CableInteraction::DraggingNew { color_index, .. } => Some(*color_index),
            CableInteraction::MovingExisting { color_index, .. } => Some(*color_index),
        }
    }

    pub fn cursor_pos(&self) -> Option<egui::Pos2> {
        match self {
            CableInteraction::Idle => None,
            CableInteraction::DraggingNew { cursor_pos, .. } => Some(*cursor_pos),
            CableInteraction::MovingExisting { cursor_pos, .. } => Some(*cursor_pos),
        }
    }
}

/// Alt-drag of a stereo pair: the partner cable follows at the same spacing
/// and plugs into the matching jack (L->L, R->R).
pub struct PairDrag {
    /// Fixed end of the partner cable.
    pub anchor: JackId,
    /// Jack kind its free end must plug into.
    pub needs_kind: apricott_common::jack::JackKind,
    pub color_index: usize,
    /// Partner plug relative to the primary plug, in base pixels.
    pub offset: egui::Vec2,
    /// Clicked jack was the first (odd-numbered, left) of its pair.
    pub primary_first: bool,
    /// Where the partner plug is drawn this frame.
    pub cursor: egui::Pos2,
    pub physics: physics::CablePhysics,
}
