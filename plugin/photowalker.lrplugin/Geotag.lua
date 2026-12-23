-- The menu item: asks photowalker where the selected photos were taken, shows
-- what it found, and on a yes writes the locations to the catalogue in one
-- step that Undo takes back.

local LrApplication = import "LrApplication"
local LrBinding = import "LrBinding"
local LrDialogs = import "LrDialogs"
local LrFunctionContext = import "LrFunctionContext"
local LrProgressScope = import "LrProgressScope"
local LrView = import "LrView"

local Photowalker = require "Photowalker"

local TITLE = "Geotag from Strava"

local function clocks()
	local items = {
		{ title = "Work it out", value = "auto" },
		{ title = "The walk's local time", value = "walk" },
		{ title = "This computer's time zone", value = "home" },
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
	for key in pairs(settings) do
		settings[key] = properties[key]
	end
	return true
end

-- The photos' places by index and the summary, or nil and the reason.
local function find(context, photos, metadata, settings)
	local lines, kept = {}, 0
	for index, photo in ipairs(photos) do
		if metadata[photo].gps and not settings.replace then
			kept = kept + 1
		else
			lines[#lines + 1] = index .. "\t" .. (metadata[photo].dateTimeOriginalISO8601 or "") .. "\n"
		end
	end
	if #lines == 0 then
		return {}, "Every photo selected already has a location."
	end

	local progress = LrProgressScope({ title = "Finding walks on Strava", functionContext = context })
	local output, reason = Photowalker.run(
		{ "match", "--clock", settings.clock, "--fast", string.format("%d", settings.fast or 0) },
		table.concat(lines)
	)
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

local function write(catalog, places)
	local status = catalog:withWriteAccessDo(TITLE, function()
		for _, place in ipairs(places) do
			place.photo:setRawMetadata("gps", place.gps)
			-- Adobe says nil clears a location but not that it clears an
			-- altitude, and an error here would undo every photo.
			if place.altitude then
				place.photo:setRawMetadata("gpsAltitude", place.altitude)
			end
		end
	end, { timeout = 30 })
	if status ~= "executed" then
		LrDialogs.message(TITLE, "Lightroom was busy, so nothing was changed. Try again.", "warning")
	end
end

LrFunctionContext.postAsyncTaskWithContext("photowalker.geotag", function(context)
	LrDialogs.attachErrorDialogToFunctionContext(context)
	local catalog = LrApplication.activeCatalog()
	local photos = catalog:getTargetPhotos()
	local metadata = catalog:batchGetRawMetadata(photos, { "dateTimeOriginalISO8601", "gps" })
	local settings = { clock = "auto", fast = 0, replace = false }

	while true do
		local places, summary = find(context, photos, metadata, settings)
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
			write(catalog, places)
			return
		elseif answer ~= "other" or not adjust(context, settings) then
			return
		end
	end
end)
