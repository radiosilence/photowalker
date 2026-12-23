-- Library > Plug-in Extras > Geotag from Track Files.

local LrDialogs = import "LrDialogs"
local LrTasks = import "LrTasks"

LrTasks.startAsyncTask(function()
	local tracks = LrDialogs.runOpenPanel({
		title = "Choose the walks",
		prompt = "Choose",
		canChooseFiles = true,
		canChooseDirectories = false,
		allowsMultipleSelection = true,
		fileTypes = { "gpx", "tcx", "fit" },
	})
	if tracks then
		require("Geotag").run(tracks)
	end
end)
