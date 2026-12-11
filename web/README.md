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
`web/public/` contains the real terminal screenshots and icons. The root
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

Production builds scan generated HTML and JavaScript for Han characters and CJK punctuation, including encoded text, then create a hashed WOFF2 variable subset (400–700) and CSS unicode-range. Only the subset and its OFL license are deployed. OpenMono remains the Latin face. For Chinese, the build also selects the matching official MiSans WOFF2 slices (400, 500, 700) and restricts their CSS ranges to site characters. These font binaries are served directly by Xiaomi; they are neither modified nor redistributed by Forge. The local Noto subset is retained as a fallback. MiSans is credited in the footer. A pinned, SHA-256-verified Noto Sans SC source is downloaded once into the build machine cache (XDG_CACHE_HOME or ~/.cache/forge-fonts). The build fails if any selected glyph is missing. Development mode uses the existing system Chinese fallback until a production build is generated.

## Font loading

Production builds also subset OpenMono for the site, preserve its original source files, calibrate fallback font metrics, and add early preload hints for the two primary OpenMono faces and up to four official MiSans slices on Chinese pages. Content-hashed CSS and font URLs prevent stale cache conflicts.

## Visual identity

The site uses a light paper-and-forest terminal aesthetic
(`#f8f8f4` canvas, `#216849` accent), genuine Forge TUI screenshots, and
tree-shaken **@lucide/astro** SVG components. Do not replace real Forge
screenshots with synthetic mockups. Keep the GitHub release matrix and download
links accurate, and preserve phone-width usability across both languages.
