-- What both menu items do: asks photowalker where the selected photos were
-- taken, shows what it found, and on a yes writes the locations to the
-- catalogue in one step that Undo takes back.

local LrApplication = import "LrApplication"
local LrBinding = import "LrBinding"
local LrDialogs = import "LrDialogs"
local LrFunctionContext = import "LrFunctionContext"
local LrProgressScope = import "LrProgressScope"
local LrView = import "LrView"

local Photowalker = require "Photowalker"

local Geotag = {}

local TITLE = "Geotag Photos"

local function clocks()
	local items = {
		{ title = "Work it out", value = "auto" },
		{ title = "The time zone each photo records", value = "camera" },
		{ title = "The walk's local time", value = "walk" },
		{ title = "Home's time zone", value = "home" },
	}
	for hours = -12, 14 do
		local offset = string.format("%s%02d:00", hours < 0 and "-" or "+", math.abs(hours))
		items[#items + 1] = { title = "UTC" .. offset, value = offset }
	end
	return items
end

-- Changes `settings`; false when cancelled.
local function adjust(context, settings)
	local f = LrView.osFactory()
	local properties = LrBinding.makePropertyTable(context)
	for key, value in pairs(settings) do
		properties[key] = value
	end
	local answer = LrDialogs.presentModalDialog({
		title = TITLE,
		actionVerb = "Try Again",
		contents = f:column({
			bind_to_object = properties,
			spacing = f:control_spacing(),
			f:row({
				f:static_text({ title = "Camera clock was set to", width = LrView.share("label") }),
				f:popup_menu({ value = LrView.bind("clock"), items = clocks() }),
			}),
			f:row({
				f:static_text({ title = "and ran fast by", width = LrView.share("label") }),
				f:edit_field({
					value = LrView.bind("fast"),
					precision = 0,
					min = -86400,
					max = 86400,
					width_in_digits = 6,
				}),
				f:static_text({ title = "seconds (negative if slow)" }),
			}),
			f:checkbox({
				title = "Replace locations that photos already have",
				value = LrView.bind("replace"),
			}),
		}),
	})
	if answer ~= "ok" then
		return false
	end
	settings.clock = properties.clock
	settings.fast = properties.fast or 0 -- nil when the field is left empty
	settings.replace = properties.replace
	return true
end

-- The photos' places by index and the summary, or nil and the reason.
local function find(context, photos, metadata, settings, tracks)
	local lines, kept = {}, 0
	for index, photo in ipairs(photos) do
		-- One that stays as it is goes without its index, since it still helps
		-- to tell what the camera's clock was set to.
		local id = index
		if metadata[photo].gps and not settings.replace then
			kept = kept + 1
			id = ""
		end
		local taken = metadata[photo].dateTimeOriginalISO8601 or ""
		lines[#lines + 1] = id .. "\t" .. taken .. "\t" .. (metadata[photo].path or "") .. "\n"
	end
	if kept == #photos then
		return {}, "Every photo selected already has a location."
	end

	local progress = LrProgressScope({ title = "Finding where photos were taken", functionContext = context })
	local arguments = { "match", "--clock", settings.clock, "--fast", string.format("%d", settings.fast) }
	for _, track in ipairs(tracks) do
		arguments[#arguments + 1] = "--track"
		arguments[#arguments + 1] = track
	end
	local output, reason = Photowalker.run(arguments, table.concat(lines))
	progress:done()
	if not output then
		return nil, reason
	end

	local places, summary = {}, {}
	for line in output:gmatch("[^\n]+") do
		local index, latitude, longitude, altitude = line:match("^place\t(%d+)\t(%S+)\t(%S+)\t(%S*)$")
		if index then
			places[#places + 1] = {
				photo = photos[tonumber(index)],
				gps = { latitude = tonumber(latitude), longitude = tonumber(longitude) },
				altitude = tonumber(altitude),
			}
		else
			summary[#summary + 1] = line:match("^say\t(.*)$")
		end
	end
	if kept > 0 then
		summary[#summary + 1] = kept .. " already had a location and will be left alone."
	end
	return places, table.concat(summary, "\n")
end

local function write(catalog, places, replace)
	local status = catalog:withWriteAccessDo(TITLE, function()
		for _, place in ipairs(places) do
			-- Read again: Lightroom stays usable during the search, so someone
			-- may have placed one by hand since.
			if replace or not place.photo:getRawMetadata("gps") then
				place.photo:setRawMetadata("gps", place.gps)
				if place.altitude then
					place.photo:setRawMetadata("gpsAltitude", place.altitude)
				elseif replace then
					-- The old place's altitude is wrong here. Adobe does not
					-- say nil clears one, and an error would undo every photo.
					pcall(place.photo.setRawMetadata, place.photo, "gpsAltitude", nil)
				end
			end
		end
	end, { timeout = 30 })
	if status ~= "executed" then
		LrDialogs.message(TITLE, "Lightroom was busy, so nothing was changed. Try again.", "warning")
	end
end

-- `tracks` are the files to find walks in; none means Strava.
function Geotag.run(tracks)
	LrFunctionContext.postAsyncTaskWithContext("photowalker.geotag", function(context)
		LrDialogs.attachErrorDialogToFunctionContext(context)
		local catalog = LrApplication.activeCatalog()
		local photos = catalog:getTargetPhotos()
		local metadata = catalog:batchGetRawMetadata(photos, { "dateTimeOriginalISO8601", "gps", "path" })
		local settings = { clock = "auto", fast = 0, replace = false }

		while true do
			local places, summary = find(context, photos, metadata, settings, tracks)
			if not places then
				LrDialogs.message(TITLE, summary, "critical")
				return
			end
			local answer
			if #places > 0 then
				answer = LrDialogs.confirm(TITLE, summary, "Geotag", "Cancel", "Adjust…")
			elseif LrDialogs.confirm(TITLE, summary, "Adjust…", "Cancel") == "ok" then
				answer = "other"
			end
			if answer == "ok" then
				write(catalog, places, settings.replace)
				return
			elseif answer ~= "other" or not adjust(context, settings) then
				return
			end
		end
	end)
end

return Geotag
