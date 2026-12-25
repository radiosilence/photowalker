local items = {
	{ title = "Geotag from Strava…", file = "FromStrava.lua", enabledWhen = "photosSelected" },
	{ title = "Geotag from Track Files…", file = "FromFiles.lua", enabledWhen = "photosSelected" },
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
	LrLibraryMenuItems = items,
	LrExportMenuItems = items,
	-- Cargo.toml's version; a test holds them together.
	VERSION = { major = 0, minor = 2, revision = 0 },
}
