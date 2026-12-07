-- Apricott: hand all audio-stream routing to Apricott -- but ONLY while
-- Apricott is actually running.
--
-- WirePlumber decides where every stream goes by running a chain of hooks on
-- a "select-target" event (find-defined -> find-default -> ... -> link).
-- While an enforcing apricott-sm is connected to PipeWire, this hook runs
-- first and stops that chain for application audio streams, so WirePlumber
-- never links, moves or re-links them. Apricott does.
--
-- While Apricott is NOT connected (not started, crashed, logged out),
-- WirePlumber routes audio normally, so no stream is left without a target.
-- A stream with no target can block the app that opened it: on 2026-12-05
-- KWin blocked on one and the Plasma session died. The only exception: a
-- stream that still has Apricott's links (they survive an Apricott crash on
-- purpose) is left as it is until Apricott comes back.
--
-- apricott-sm --enforce marks its PipeWire connection with the client
-- property apricott.session-manager=true; read-only modes never do.
--
-- WirePlumber keeps doing only hardware work: detecting sound cards and
-- Bluetooth devices, choosing device profiles, cameras/screen-sharing (video
-- is untouched), peak-meter streams (stream.monitor) used by volume UIs, and
-- the internal stream halves of virtual devices/filters (node.link-group).

log = Log.open_topic ("s-apricott")

apricott_clients = ObjectManager {
  Interest {
    type = "client",
    Constraint { "apricott.session-manager", "=", "true", type = "pw" },
  }
}

-- Links Apricott made (they carry apricott.managed=true).
apricott_links = ObjectManager {
  Interest {
    type = "link",
    Constraint { "apricott.managed", "=", "true", type = "pw" },
  }
}

local function apricott_alive ()
  return apricott_clients:lookup () ~= nil
end

local function has_apricott_link (node_id)
  if node_id == nil then
    return false
  end
  for l in apricott_links:iterate () do
    local p = l.properties
    if p ["link.output.node"] == node_id or p ["link.input.node"] == node_id then
      return true
    end
  end
  return false
end

local function rescan (why)
  log:notice ("Apricott " .. why .. "; re-evaluating stream routing")
  local source = Plugin.find ("standard-event-source")
  if source then
    source:call ("schedule-rescan", "linking")
  end
end

apricott_clients:connect ("object-added", function (_, client)
  log:notice ("Apricott connected (client " .. tostring (client["bound-id"]) .. "): audio routing handed over")
end)

-- Apricott went away: let WirePlumber route every stream that is now
-- waiting, so nothing is left without sound.
apricott_clients:connect ("object-removed", function (_, client)
  rescan ("disconnected (client " .. tostring (client["bound-id"]) .. ")")
end)

apricott_clients:activate ()
apricott_links:activate ()

SimpleEventHook {
  name = "apricott/audio-handover",
  before = "linking/find-defined-target",
  interests = {
    EventInterest {
      Constraint { "event.type", "=", "select-target" },
    },
  },
  execute = function (event)
    local si = event:get_subject ()
    local props = si.properties
    local class = props ["media.class"] or ""
    if not (class:find ("^Stream/") and class:find ("Audio")
        and props ["stream.monitor"] ~= "true"
        and props ["node.link-group"] == nil) then
      return -- not an app audio stream: WirePlumber's business
    end
    if apricott_alive () then
      log:info (si, "audio stream routing handed to Apricott: " .. tostring (props ["node.name"]))
      event:stop_processing ()
    elseif has_apricott_link (props ["node.id"]) then
      -- Apricott is down but its links for this stream survived: keep them.
      log:info (si, "Apricott down; keeping its surviving links for " .. tostring (props ["node.name"]))
      event:stop_processing ()
    end
    -- otherwise: Apricott absent, normal WirePlumber routing
  end
}:register ()
