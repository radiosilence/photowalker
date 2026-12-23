-- Runs the photowalker program that ships inside the plug-in, which does all
-- the work. LrTasks.execute gives back only an exit status, so what goes in and
-- comes out passes through temporary files.

local LrFileUtils = import "LrFileUtils"
local LrPathUtils = import "LrPathUtils"
local LrTasks = import "LrTasks"

local Photowalker = {}

local function quote(text)
	return "'" .. text:gsub("'", "'\\''") .. "'"
end

local function read(path)
	local file = io.open(path, "rb")
	if not file then
		return ""
	end
	local text = file:read("*a")
	file:close()
	return text
end

-- Returns what the program wrote, or nil and the reason it failed. Call it
-- from a task: it waits, and Lightroom carries on.
function Photowalker.run(arguments, input)
	if WIN_ENV then
		return nil, "Photowalker runs on macOS only."
	end
	-- Unique because the input file is made before anything else can run.
	local input_path = LrFileUtils.chooseUniqueFileName(
		LrPathUtils.child(LrPathUtils.getStandardFilePath("temp"), "photowalker.in")
	)
	local paths = { input = input_path, output = input_path .. ".out", errors = input_path .. ".err" }
	-- The input can hold the Strava app's secret and the program can wait
	-- minutes for a sign-in, so the file goes as soon as the shell has it open.
	local command = {
		"{ rm -f " .. quote(paths.input) .. "; exec",
		quote(LrPathUtils.child(_PLUGIN.path, "photowalker")),
	}
	for _, argument in ipairs(arguments) do
		command[#command + 1] = quote(argument)
	end
	command[#command + 1] = "; } <" .. quote(paths.input)
	command[#command + 1] = ">" .. quote(paths.output)
	command[#command + 1] = "2>" .. quote(paths.errors)

	local ran, status = LrTasks.pcall(function()
		local file = assert(io.open(paths.input, "wb"))
		file:write(input or "")
		file:close()
		return LrTasks.execute(table.concat(command, " "))
	end)
	local output, errors = read(paths.output), read(paths.errors)
	for _, path in pairs(paths) do
		os.remove(path)
	end

	if not ran then
		return nil, tostring(status)
	end
	if status ~= 0 then
		-- The last line is the reason; those before it are progress.
		return nil, errors:match("([^\n]+)\n*$") or "Photowalker could not be started."
	end
	return output
end

return Photowalker
