-- The plug-in's panel in the Plug-in Manager, where Strava is connected.

local LrDialogs = import "LrDialogs"
local LrTasks = import "LrTasks"
local LrView = import "LrView"

local Photowalker = require "Photowalker"

-- Runs a command that ends by saying whether Strava is connected.
local function run(properties, waiting, arguments)
	LrTasks.startAsyncTask(function()
		properties.busy = true
		properties.status = waiting
		local output, reason = Photowalker.run(arguments)
		if not output then
			LrDialogs.message("Photowalker", reason, "critical")
			output = Photowalker.run({ "status" }) or ""
		end
		properties.status = output:match("[^\n]+") or "Unknown"
		properties.busy = false
	end)
end

return {
	startDialog = function(properties)
		run(properties, "Checking…", { "status" })
	end,

	sectionsForTopOfDialog = function(f, properties)
		local idle = LrView.bind({
			key = "busy",
			transform = function(busy)
				return not busy
			end,
		})
		return {
			{
				title = "Strava",
				synopsis = LrView.bind("status"),
				bind_to_object = properties,
				f:static_text({ title = LrView.bind("status"), fill_horizontal = 1 }),
				f:static_text({
					title = "Leave the box for private activities ticked: it also shows the parts\n"
						.. "of a walk that a privacy zone hides.",
				}),
				f:row({
					f:push_button({
						title = "Connect",
						enabled = idle,
						action = function()
							run(properties, "Waiting for you to sign in, in the browser…", { "connect" })
						end,
					}),
					f:push_button({
						title = "Disconnect",
						enabled = idle,
						action = function()
							run(properties, "Disconnecting…", { "disconnect" })
						end,
					}),
				}),
			},
		}
	end,
}
