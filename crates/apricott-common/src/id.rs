use slotmap::{new_key_type, Key};

new_key_type! {
    pub struct ModuleId;
    pub struct JackId;
    pub struct CableId;
}

// slotmap keys to/from stable u64 for ipc
impl ModuleId {
    pub fn to_ffi(self) -> u64 {
        self.data().as_ffi()
    }
    pub fn from_ffi(v: u64) -> Self {
        slotmap::KeyData::from_ffi(v).into()
    }
}

impl JackId {
    pub fn to_ffi(self) -> u64 {
        self.data().as_ffi()
    }
    pub fn from_ffi(v: u64) -> Self {
        slotmap::KeyData::from_ffi(v).into()
    }
}

impl CableId {
    pub fn to_ffi(self) -> u64 {
        self.data().as_ffi()
    }
    pub fn from_ffi(v: u64) -> Self {
        slotmap::KeyData::from_ffi(v).into()
    }
}
