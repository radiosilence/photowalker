-- Enough of Lightroom's SDK to run the plug-in: `photos` in, `answers` to its
-- dialogs in order, and what it showed in `shown`. `execute`, `plugin` and
-- `temp` come from the test.

_PLUGIN = { path = plugin }
package.path = plugin .. "/?.lua"
shown = {}

local function answer(kind, title, text)
	shown[#shown + 1] = text
	local given = table.remove(answers, 1) or error("an unexpected " .. kind .. ": " .. tostring(text))
	-- A function is what the person did elsewhere before answering.
	return type(given) == "function" and given() or given
end

local inside = false
for _, photo in ipairs(photos) do
	function photo:getRawMetadata(key)
		return self[key]
	end
	function photo:setRawMetadata(key, value)
		assert(inside, "metadata was set outside a write")
		self[key] = value
	end
end

local catalog = {}
function catalog:getTargetPhotos()
	return photos
end
function catalog:batchGetRawMetadata(asked, keys)
	local found = {}
	for _, photo in ipairs(asked) do
		found[photo] = {}
		for _, key in ipairs(keys) do
			found[photo][key] = photo[key]
		end
	end
	return found
end
function catalog:withWriteAccessDo(_, write)
	inside = true
	write()
	inside = false
	return "executed"
end

-- Any view is a table that remembers its arguments.
local views = setmetatable({}, {
	__index = function()
		return function(_, arguments)
			return arguments
		end
	end,
})

local modules = {
	LrApplication = { activeCatalog = function() return catalog end },
	LrBinding = { makePropertyTable = function() return {} end },
	LrDialogs = {
		attachErrorDialogToFunctionContext = function() end,
		confirm = function(title, text) return answer("question", title, text) end,
		message = function(title, text) shown[#shown + 1] = text end,
		runOpenPanel = function() return answer("panel", "open", "open") end,
		-- An answer here is what the person changed.
		presentModalDialog = function(dialog)
			for key, value in pairs(answer("dialog", dialog.title, dialog.title)) do
				dialog.contents.bind_to_object[key] = value
			end
			return "ok"
		end,
	},
	LrFileUtils = { chooseUniqueFileName = function(path) return path end },
	LrFunctionContext = { postAsyncTaskWithContext = function(_, task) task({}) end },
	LrHttp = {},
	LrPathUtils = {
		child = function(directory, name) return directory .. "/" .. name end,
		getStandardFilePath = function() return temp end,
	},
	LrProgressScope = function() return { done = function() end } end,
	LrTasks = {
		execute = execute,
		pcall = pcall,
		startAsyncTask = function(task) task() end,
	},
	LrView = {
		bind = function(key) return key end,
		osFactory = function() return views end,
		share = function(key) return key end,
	},
}

function import(name)
	return assert(modules[name], "no " .. name .. " here")
end

-- The Plug-in Manager's panel: presses the button with this title.
function press(title, properties)
	local panel = dofile(plugin .. "/PluginInfo.lua")
	local function find(view)
		if type(view) == "table" then
			if view.title == title and view.action then
				return view
			end
			for _, child in pairs(view) do
				local found = child ~= properties and find(child)
				if found then
					return found
				end
			end
		end
	end
	find(panel.sectionsForTopOfDialog(views, properties)).action()
	return properties.status
end
