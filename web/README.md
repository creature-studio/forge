# Forge Website (Astro)

The official Forge site is statically generated with Astro and published at
`https://forge.runs-on.dev/` on GitHub Pages.

## Local development

Requires Node.js 22+ and npm.

```sh
cd web
npm ci
npm run dev
npm run build
cd ..
python3 scripts/check-site-seo.py
```

`web/dist/` is the production output and is the only directory deployed.
`web/public/assets/current/` holds the three real product screenshots shared by the homepage, practical guides and root README. Keep their paths and captions in sync: Files, source control and a local shell session. Never illustrate an AI response with a plain shell capture. `web/public/` also contains the detailed guide images and icons. The root
`install.sh` is copied to `web/public/install.sh` before each production build,
so the download stays in sync. The public directory also contains `robots.txt`.
Astro's sitemap integration generates `sitemap-index.xml` and
`sitemap-0.xml`. All links preserve the `/` base path.

- `src/pages/` owns `/`, `/en/`, `/guide/`, `/en/guide/`, `/releases/`, and `/en/releases/`.
- `src/layouts/Base.astro` provides shared navigation, SEO metadata, canonical
  and language alternatives, syncing the software version directly from the
  workspace `Cargo.toml`.
- `src/components/Landing.astro` and `src/components/Preview.astro` implement
  the full-bleed poster hero, interactive TUI workspace switcher, and cardless
  architectural ledger.
- `src/components/DocsLayout.astro` and `src/components/ReleasesPage.astro`
  power the two-column documentation workspace and changelog timeline.
- `src/styles/main.css` and `src/styles/landing.css` hold the design tokens,
  editorial grid, responsive rules, and accessible focus styles.
- `scripts/check-site-seo.py` validates the built output, links, schema, and
  sitemap.

## Build-time Chinese font subset

Production builds scan generated HTML and JavaScript for Han characters and CJK punctuation, including encoded text, then generate a single content-hashed MiSans VF WOFF2 containing only the used glyphs, preserving the original variation axis and outlines. The site owner confirmed permission for glyph-only web embedding. The original source is obtained from the official Xiaomi archive using a pinned ZIP range, checked against SHA-256, and cached outside the repository. Neither the source TTF nor the archive is shipped. A minimal Noto Sans SC OFL subset covers only codepoints absent from MiSans, if any. English and code retain OpenMono. MiSans is credited in the footer. Development mode uses system CJK fallback. If Xiaomi updates the archive, verify the new official source and update the pinned range and hash.

## Font loading

Production builds also subset OpenMono for the site, preserve its original source files, calibrate fallback font metrics, and add early preload hints for the two primary OpenMono faces and the single local MiSans VF on Chinese pages. Content-hashed CSS and font URLs prevent stale cache conflicts.

## Visual identity

The site uses a light paper-and-forest terminal aesthetic
(`#f8f8f4` canvas, `#216849` accent), genuine Forge TUI screenshots, and
tree-shaken **@lucide/astro** SVG components. Do not replace real Forge
screenshots with synthetic mockups. Keep the GitHub release matrix and download
links accurate, and preserve phone-width usability across both languages.
