// Run with node and playwright-core (Chromium headless shell installed).
// The silent fixture temporarily becomes Now Playing. Do not send media keys.
const { chromium } = require("playwright-core");
const { execFileSync } = require("node:child_process");
const { resolve } = require("node:path");

const messages = execFileSync("cargo", [
    "test", "--release", "--locked", "-p", "igo-desktop", "--bin", "iGo",
    "--no-run", "--message-format=json-render-diagnostics"
], { cwd: resolve(__dirname, ".."), encoding: "utf8", maxBuffer: 16 << 20 });
const binary = messages.trim().split("\n").map(line => JSON.parse(line))
    .find(m => m.target?.name === "iGo" && m.executable).executable;
const check = name => execFileSync(binary, [name, "--ignored"], { stdio: "inherit" });

async function verify() {
    const browser = await chromium.launch({
        headless: true,
        ignoreDefaultArgs: ["--mute-audio", "--disable-features"],
        args: ["--autoplay-policy=no-user-gesture-required",
            "--enable-features=HardwareMediaKeyHandling,MediaSessionService"]
    });
    try {
        const page = await browser.newPage();
        const cover = await page.evaluate(() => {
            const canvas = document.createElement("canvas");
            canvas.width = canvas.height = 512;
            const ctx = canvas.getContext("2d");
            ctx.fillStyle = "#5949ac";
            ctx.fillRect(0, 0, 512, 512);
            return canvas.toDataURL().split(",")[1];
        });
        await page.route("**/*", route => route.request().url().endsWith("/cover.png")
            ? route.fulfill({ contentType: "image/png", body: Buffer.from(cover, "base64") })
            : route.fulfill({ contentType: "text/html", body: "<title>iGo Fixture</title><audio></audio>" }));
        await page.goto("http://localhost/");
        await page.evaluate(async () => {
            // 30 seconds of zero-valued 16-bit mono PCM at 8 kHz.
            const wave = new Uint8Array(44 + 480000);
            const data = new DataView(wave.buffer);
            for (const [offset, tag] of [[0, "RIFF"], [8, "WAVEfmt "], [36, "data"]])
                wave.set(new TextEncoder().encode(tag), offset);
            for (const [offset, n] of [[4, wave.length - 8], [16, 16], [24, 8000], [28, 16000], [40, 480000]])
                data.setUint32(offset, n, true);
            for (const [offset, n] of [[20, 1], [22, 1], [32, 2], [34, 16]])
                data.setUint16(offset, n, true);
            const audio = document.querySelector("audio");
            audio.src = URL.createObjectURL(new Blob([wave], { type: "audio/wav" }));
            await audio.play();
            navigator.mediaSession.metadata = new MediaMetadata({
                title: "iGo Fixture", artist: "Test Artist",
                artwork: [{ src: "/cover.png", sizes: "512x512", type: "image/png" }]
            });
            navigator.mediaSession.playbackState = "playing";
        });
        await page.waitForTimeout(1700);
        check("live_browser_metadata");
        await page.evaluate(() => {
            document.querySelector("audio").pause();
            navigator.mediaSession.playbackState = "paused";
        });
        await page.waitForTimeout(600);
        check("paused_browser_metadata");
    } finally {
        await browser.close();
    }
}
verify().catch(error => { console.error(error); process.exitCode = 1; });
