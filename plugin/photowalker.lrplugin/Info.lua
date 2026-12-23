local geotag = {
	title = "Geotag from Strava…",
	file = "Geotag.lua",
	enabledWhen = "photosSelected",
}

return {
	LrSdkVersion = 6.0,
	LrSdkMinimumVersion = 6.0,
	LrToolkitIdentifier = "cc.blit.photowalker",
	LrPluginName = "Photowalker",
	LrPluginInfoUrl = "https://github.com/radiosilence/photowalker",
	LrPluginInfoProvider = "PluginInfo.lua",
	-- Library > Plug-in Extras, and File > Plug-in Extras, which is there in
	-- every module.
	LrLibraryMenuItems = { geotag },
	LrExportMenuItems = { geotag },
	-- Cargo.toml's version; a test holds them together.
	VERSION = { major = 0, minor = 0, revision = 0 },
}
