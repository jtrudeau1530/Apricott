use mlua::prelude::*;

/// Register the `apricott` utility table for Lua scripts.
pub fn register_api(lua: &Lua) -> LuaResult<()> {
    let apricott = lua.create_table()?;

    apricott.set(
        "db_to_linear",
        lua.create_function(|_, db: f64| Ok(10.0_f64.powf(db / 20.0)))?,
    )?;

    apricott.set(
        "linear_to_db",
        lua.create_function(|_, linear: f64| {
            if linear <= 0.0 {
                Ok(-f64::INFINITY)
            } else {
                Ok(20.0 * linear.log10())
            }
        })?,
    )?;

    apricott.set(
        "clamp",
        lua.create_function(|_, (val, min, max): (f64, f64, f64)| Ok(val.max(min).min(max)))?,
    )?;

    apricott.set(
        "lerp",
        lua.create_function(|_, (a, b, t): (f64, f64, f64)| Ok(a + (b - a) * t))?,
    )?;

    lua.globals().set("apricott", apricott)?;
    Ok(())
}
