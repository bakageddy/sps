import { redirect } from "@sveltejs/kit";
import { WEB } from "$lib/target";

// The browser build has no Glowroot (its client is desktop-only Rust): a
// typed or bookmarked /glowroot lands on Ingest instead.
export function load() {
	if (WEB) redirect(307, "/");
}
