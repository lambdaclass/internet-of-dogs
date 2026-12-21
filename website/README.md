# Internet of Dogs website

The landing page and blog for Internet of Dogs, built with [Zola](https://www.getzola.org/) 0.23.6. The site is self-contained: its templates, styles, and SVG marks live in this directory, with no theme submodule, no JavaScript framework, and no external fonts.

## Build and preview

From this directory:

```sh
zola serve           # live preview at http://127.0.0.1:1111
zola build           # writes the site to public/ (ignored by git)
zola check           # builds without rendering and checks internal and external links
```

`zola check` fetches every external link in the Markdown content, so it needs network access.

## Layout

| Path | Contents |
| --- | --- |
| `config.toml` | Site settings: `base_url`, Atom and RSS feeds, the `tags` taxonomy, syntax highlighting (`github-light` / `github-dark`), the Spanish language (`[languages.es]`), and the UI strings of both languages (`[translations]` and `[languages.es.translations]`). |
| `content/_index.md`, `content/_index.es.md` | Landing page copy in English and Spanish. Every section's text is in the `[extra]` front matter; the Markdown body is the "Try it without a collar" quickstart. The flow figure's `*_parts` strings are split on ` · ` and set one per line. |
| `content/blog/` | Blog posts, each as `<slug>.md` (English) and `<slug>.es.md` (Spanish). `_index.md` and `_index.es.md` sort them by date, newest first. |
| `templates/` | Tera 2 templates. `base.html` is the shared layout (including the language switcher and language detection), `components.html` holds the reusable components (logo, GitHub mark, flags, post entry, post metadata), and Zola registers them globally. |
| `static/css/style.css` | The design system: tokens, light and dark palettes, layout, and article typography. The look is deliberately an engineering notebook, not a product template: 1px hairline rules instead of cards and shadows, 2px corners, numbered sections, and monospace only for codes, dates, specs, and status markers. |
| `static/images/concept-render.jpg` | A copy of `hardware/enclosure/prototype/concept-render.jpg`. |

## Languages

The site is in English (the default, at `/`) and Spanish (at `/es/`). A Spanish file is the English file name with `.es` before `.md`; Zola links the two as translations, and each language has its own blog index, tags (`/es/tags/`), and feeds (`/es/atom.xml`, `/es/rss.xml`).

- **UI strings** (navigation, buttons, labels, the date format) are in `config.toml`, read in templates with `trans(key="...", lang=lang)`. Add every new key to both `[translations]` and `[languages.es.translations]`: a key missing from either one fails the build.
- **Links in templates** pass `lang=lang` to `get_url`, `get_section`, and `get_taxonomy_url`, so a Spanish page links only to Spanish pages. In Markdown, link a Spanish post to another Spanish post with `@/blog/<slug>.es.md`.
- **The flag switcher** at the right of the navbar goes to the exact translation of the current page when there is one (otherwise to the other language's blog index, tag index, or home page) and stores the choice in `localStorage` as `iod_lang`.
- **Language detection:** a small script in `<head>` runs on a visitor's arrival from outside the site. If no choice is stored and the browser's first supported language (`navigator.languages`) is not the page's language, it replaces the page with its translation. It never redirects a page without an exact translation (tag pages, the 404 page), a crawler, or a visitor whose browser blocks `localStorage`. It works out the base path from the URL, so it works both under `zola serve` and on GitHub Pages.

## Writing a post

Write each post in both languages. Add `content/blog/<slug>.md`:

```toml
+++
title = "Post title"
description = "One or two sentences, used for post lists, feeds, and social previews."
date = 2026-12-21
[taxonomies]
tags = ["firmware"]
+++

Intro paragraph.

<!-- more -->

The rest of the post.
```

Then add the Spanish translation as `content/blog/<slug>.es.md`, with the same slug and `date` and a Spanish `title`, `description`, and tags (Spanish tags are separate terms, for example `privacidad` for `privacy`). Until the translation exists, the Spanish blog does not list the post, and the switcher on the English post leads to the Spanish blog index.

Zola 0.23 also runs Tera over Markdown content, so wrap a literal `{{`, `{%`, or `{#` in `{% raw %}...{% endraw %}`. Keep claims in line with the repository's README, ROADMAP, and bring-up logs, and link to the source.

## Concept render

`static/images/concept-render.jpg` is a concept render of the unprinted dev-kit prototype enclosure, not a photograph. Keep that caption wherever the image appears.
