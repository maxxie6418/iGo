// JavaScript for Automation. Only address already running players. Check
// both the player and track again immediately before executing an action.
ObjC.import("AppKit");
function run(args) {
    const players = ["com.apple.Music", "com.spotify.client"];
    let selected = null, unavailable = false;
    for (const id of players) {
        const apps = $.NSRunningApplication.runningApplicationsWithBundleIdentifier(id);
        if (Number(apps.count) === 0) continue;
        try {
            const app = Application(Number(apps.objectAtIndex(0).processIdentifier));
            const state = app.playerState();
            if (state !== "playing" && state !== "paused") continue;
            const track = app.currentTrack;
            const info = { player: id, id: String(track.id()), title: track.name() || "",
                artist: track.artist() || "", playing: state === "playing" };
            if (!selected || info.playing) selected = info;
            if (info.playing) break;
        } catch (_) {
            unavailable = true;
        }
    }
    if (!selected && unavailable) throw new Error("Player unavailable");
    if (args.length && selected && args[1] === selected.player && args[2] === selected.id) {
        const apps = $.NSRunningApplication.runningApplicationsWithBundleIdentifier(selected.player);
        if (Number(apps.count) === 0) return "null";
        const app = Application(Number(apps.objectAtIndex(0).processIdentifier));
        if (String(app.currentTrack.id()) !== selected.id) return "null";
        switch (args[0]) {
            case "play": if (!selected.playing) app.play(); break;
            case "pause": if (selected.playing) app.pause(); break;
            case "prev": app.previousTrack(); break;
            case "next": app.nextTrack(); break;
        }
        return run([]);
    }
    return JSON.stringify(selected);
}
