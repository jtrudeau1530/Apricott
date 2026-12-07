use std::collections::HashMap;

use mlua::prelude::*;

/// One Lua VM per scripted module, owned by the audio thread.
pub struct ScriptRuntime {
    vms: HashMap<u32, LuaVm>,
}

struct LuaVm {
    lua: Lua,
    // cached registry key for process()
    process_fn: LuaRegistryKey,
}

impl ScriptRuntime {
    pub fn new() -> Self {
        Self {
            vms: HashMap::new(),
        }
    }

    /// Load a script under `script_id`. Only on graph rebuild, not on the audio path.
    pub fn load_script(&mut self, script_id: u32, source: &str) -> Result<(), String> {
        // already loaded with this id
        if self.vms.contains_key(&script_id) {
            return Ok(());
        }

        let lua = Lua::new();

        // Luau sandbox: no filesystem, network or OS access
        lua.sandbox(true).map_err(|e| format!("Sandbox init failed: {e}"))?;

        super::api::register_api(&lua).map_err(|e| format!("API registration failed: {e}"))?;

        // the script should define a `process` function
        lua.load(source)
            .exec()
            .map_err(|e| format!("Script load failed: {e}"))?;

        let globals = lua.globals();
        let process_fn: LuaFunction = globals
            .get("process")
            .map_err(|e| format!("Script must define process(): {e}"))?;
        let key = lua
            .create_registry_value(process_fn)
            .map_err(|e| format!("Registry key failed: {e}"))?;

        self.vms.insert(script_id, LuaVm { lua, process_fn: key });
        log::debug!("Loaded Lua script id={script_id}");
        Ok(())
    }

    /// Run a script's process(inputs, outputs, params, frame_count) for one block.
    pub fn process(
        &self,
        script_id: u32,
        input_channels: &[&[f32]],
        output_channels: &mut [&mut [f32]],
        params: &[f32],
        frame_count: u32,
    ) -> Result<(), String> {
        let vm = self
            .vms
            .get(&script_id)
            .ok_or_else(|| format!("Script id={script_id} not loaded"))?;

        let process_fn: LuaFunction = vm
            .lua
            .registry_value(&vm.process_fn)
            .map_err(|e| format!("Registry lookup failed: {e}"))?;

        let lua_inputs = vm
            .lua
            .create_table()
            .map_err(|e| format!("Table creation failed: {e}"))?;
        for (i, ch) in input_channels.iter().enumerate() {
            let t = slice_to_lua_table(&vm.lua, ch)?;
            lua_inputs
                .set(i + 1, t)
                .map_err(|e| format!("Input table set failed: {e}"))?;
        }

        // outputs start as zeros
        let lua_outputs = vm
            .lua
            .create_table()
            .map_err(|e| format!("Table creation failed: {e}"))?;
        for i in 0..output_channels.len() {
            let t = vm
                .lua
                .create_table()
                .map_err(|e| format!("Table creation failed: {e}"))?;
            for j in 1..=(frame_count as usize) {
                t.set(j, 0.0f32)
                    .map_err(|e| format!("Output init failed: {e}"))?;
            }
            lua_outputs
                .set(i + 1, t)
                .map_err(|e| format!("Output table set failed: {e}"))?;
        }

        let lua_params = vm
            .lua
            .create_table()
            .map_err(|e| format!("Table creation failed: {e}"))?;
        for (i, &val) in params.iter().enumerate() {
            lua_params
                .set(i + 1, val)
                .map_err(|e| format!("Param set failed: {e}"))?;
        }

        process_fn
            .call::<()>((&lua_inputs, &lua_outputs, &lua_params, frame_count))
            .map_err(|e| format!("Script process() failed: {e}"))?;

        for (i, ch) in output_channels.iter_mut().enumerate() {
            let t: LuaTable = lua_outputs
                .get(i + 1)
                .map_err(|e| format!("Output read failed: {e}"))?;
            for j in 0..frame_count as usize {
                ch[j] = t
                    .get::<f32>(j + 1)
                    .map_err(|e| format!("Sample read failed: {e}"))?;
            }
        }

        Ok(())
    }

    /// Remove a script VM when its module leaves the graph.
    pub fn remove_script(&mut self, script_id: u32) {
        self.vms.remove(&script_id);
    }

    /// Remove all scripts not in `ids`. Run on graph rebuild.
    pub fn retain_scripts(&mut self, active_ids: &[u32]) {
        self.vms.retain(|id, _| active_ids.contains(id));
    }
}

// f32 slice -> Lua table (1-indexed).
fn slice_to_lua_table(lua: &Lua, data: &[f32]) -> Result<LuaTable, String> {
    let t = lua
        .create_table()
        .map_err(|e| format!("Table creation failed: {e}"))?;
    for (i, &val) in data.iter().enumerate() {
        t.set(i + 1, val)
            .map_err(|e| format!("Table set failed: {e}"))?;
    }
    Ok(t)
}
