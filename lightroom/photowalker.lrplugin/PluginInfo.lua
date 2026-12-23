-- The plug-in's panel in the Plug-in Manager, where Strava is connected.

local LrDialogs = import "LrDialogs"
local LrHttp = import "LrHttp"
local LrTasks = import "LrTasks"
local LrView = import "LrView"

local Photowalker = require "Photowalker"

-- Runs a command that ends by saying whether Strava is connected.
local function run(properties, waiting, arguments, input)
	LrTasks.startAsyncTask(function()
		properties.busy = true
		properties.status = waiting
		local output, reason = Photowalker.run(arguments, input)
		if not output then
			LrDialogs.message("Photowalker", reason, "critical")
			output = Photowalker.run({ "status" }) or ""
		end
		properties.status = output:match("[^\n]+") or "Unknown"
		if properties.status:find("^Connected") then
			properties.clientId, properties.clientSecret = "", ""
		end
		properties.busy = false
	end)
end

local function trimmed(text)
	return (text or ""):match("^%s*(.-)%s*$")
end

return {
	startDialog = function(properties)
		properties.clientId, properties.clientSecret = "", ""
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
					title = "Create an app at strava.com/settings/api, with 127.0.0.1 as its\n"
						.. "Authorization Callback Domain, and copy its ID and secret here.",
				}),
				f:row({
					f:static_text({ title = "Client ID", width = LrView.share("label") }),
					f:edit_field({ value = LrView.bind("clientId"), immediate = true, width_in_chars = 12 }),
				}),
				f:row({
					f:static_text({ title = "Client secret", width = LrView.share("label") }),
					f:password_field({ value = LrView.bind("clientSecret"), immediate = true, width_in_chars = 32 }),
				}),
				f:row({
					f:push_button({
						title = "Connect",
						enabled = idle,
						action = function()
							run(
								properties,
								"Waiting for you to sign in, in the browser…",
								{ "connect" },
								trimmed(properties.clientId) .. "\n" .. trimmed(properties.clientSecret) .. "\n"
							)
						end,
					}),
					f:push_button({
						title = "Disconnect",
						enabled = idle,
						action = function()
							run(properties, "Disconnecting…", { "disconnect" })
						end,
					}),
					f:push_button({
						title = "Open strava.com/settings/api",
						action = function()
							LrHttp.openUrlInBrowser("https://www.strava.com/settings/api")
						end,
					}),
				}),
			},
		}
	end,
}
