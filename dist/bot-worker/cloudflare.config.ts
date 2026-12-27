// BackTape Bot's ears. Deploy: cd dist/bot-worker && npm ci && npm run deploy
// The Worker's secrets are kept by Cloudflare, not here:
//   WEBHOOK_SECRET  the same text as in the repository's webhook
//   GITHUB_TOKEN    fine-grained, this repository only, "Actions: read and write", nothing else
import { defineConfig } from "cf/config";

export default defineConfig({
	worker: {
		name: "backtape-bot",
		compatibilityDate: "2026-12-01",
		entrypoint: "worker.js",
		workersDev: true,
		previewUrls: false,
	},
});
