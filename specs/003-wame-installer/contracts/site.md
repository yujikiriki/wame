# Contract: `site/index.html`

One file. Inline `<style>` and one inline `<script>`. No `<script src>`, no `<link rel="stylesheet">`, no
external `src=`, `url(` or `@import`. Plain `<a href>` links may go to `github.com/yujikiriki/wame…`
only. Published at `https://yujikiriki.github.io/wame/`.

## Language

- Every content block exists twice: `<… lang="en" data-pair="ID">` and `<… lang="es" data-pair="ID">`,
  same `ID`, same order.
- A switch (`EN · ES`) sets `document.documentElement.dataset.lang` and stores it in `localStorage`
  (`wame.lang`; access wrapped in try/catch). First visit: `navigator.language` starting with `es` →
  `es`, else `en`.
- CSS hides `[lang]` blocks of the other language only under `html[data-lang]`; without JS both show.
- `<html lang="en">` by default; the script updates it.

## Structure (both languages)

1. Header: "wame", one-line description, the inline SVG glyph, the language switch.
2. **Part I — For friends, family and fools / Para amigos, familia y despistados**:
   § What it does · § What you need · § Download (button → fixed latest link, plus "all releases") ·
   § Install (four steps: open the file; macOS blocks it → System Settings → Privacy & Security →
   Open Anyway; click through the installer; turn on Wame under Full Disk Access and restart Claude
   Desktop) · § Things to ask Claude (five examples) · § What stays private · § Remove it.
3. **Part II — Technical notes / Notas técnicas**:
   § How it works · § MCP tools (table of the seven: `list_chats`, `get_chat_messages`,
   `search_messages`, `get_message_context`, `list_contacts`, `get_stats`, `get_sync_status`) ·
   § Command line (table) · § Configuration and scope · § Guarantees · § What the installer changes ·
   § Verify a download (`shasum -a 256 -c SHA256SUMS`, `pkgutil --check-signature`, `codesign -dv
   --verbose=4`) · § Build from source · § How releases are made · § Source (repo link).
4. Footer: version-independent; licence/repo link.

## Style

Serif stack per research R12; column ≤ 36rem with side padding ≥ 1rem; `§ n` small-caps headings;
tables with top/mid/bottom rules only; dark palette under `prefers-color-scheme: dark`; `@media print`
hides the switch and shows both parts; no screenshots.

## Checks (`crates/wame/tests/site.rs`)

- each `data-pair` ID occurs exactly once with `lang="en"` and once with `lang="es"`;
- the fixed latest link is present;
- all seven tool names are present;
- no forbidden external reference (rules above);
- style and language hooks are present: `font-variant: small-caps`, `max-width` ≤ 36rem,
  `prefers-color-scheme: dark`, `@media print`, `navigator.language`, the `html[data-lang]` hiding rule.
