/**
 * A pairing link: the web client opened at `…/#pair=XXXX-XXXX`.
 *
 * Something on the box that already trusts the person (cmd-twr's "Open Okena")
 * mints a pairing code with `okena pair` and opens the web client with it in
 * the fragment, so nobody types it. A fragment never reaches a server, a proxy
 * or an access log; the code is single-use and lives 60 s, and it is taken out
 * of the address bar before anything else runs.
 */

/** The pairing code in a location hash (`#pair=…`, alone or among other `&` params). */
export function pairCodeFromHash(hash: string): string | null {
  const params = new URLSearchParams(hash.replace(/^#/, ""));
  const code = params.get("pair")?.trim().toUpperCase();
  return code ? code : null;
}

/** The hash with `pair` taken out; empty when nothing else was in it. */
export function hashWithoutPair(hash: string): string {
  const params = new URLSearchParams(hash.replace(/^#/, ""));
  params.delete("pair");
  const rest = params.toString();
  return rest ? `#${rest}` : "";
}

/**
 * Take the pairing code out of the current address, if there is one, so a
 * reload, a bookmark or a shared screenshot never carries it.
 */
export function takePairCodeFromLocation(): string | null {
  const code = pairCodeFromHash(window.location.hash);
  if (code) {
    const { pathname, search } = window.location;
    window.history.replaceState(null, "", pathname + search + hashWithoutPair(window.location.hash));
  }
  return code;
}
