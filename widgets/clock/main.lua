-- First-party clock widget.
-- The host supplies the current local time; the sandbox has no clock of its own.
function render(now)
  return {
    lines = {
      now,
      "清序桌面 · NeatPane",
    },
  }
end
