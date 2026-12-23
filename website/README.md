# Internet of Dogs website

The website for Internet of Dogs: a product landing for dog owners (`/`), a technical "Build in the open" landing for engineers and makers (`/build/`), and a blog. It is built with [Zola](https://www.getzola.org/) 0.23.6. The site is self-contained: its templates, styles, and SVG marks live in this directory, with no theme submodule, no JavaScript framework, and no external fonts.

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
| `config.toml` | Site settings: `base_url` (the production root, `https://internet-of-dogs.lambdaclass.com`), `app_url` (the user web app, which the backend serves at `/app` on the same host), Atom and RSS feeds, the `tags` taxonomy, syntax highlighting (`github-light` / `github-dark`), the Spanish language (`[languages.es]`), and the UI strings of both languages (`[translations]` and `[languages.es.translations]`). |
| `content/_index.md`, `content/_index.es.md` | Product landing copy in English and Spanish, all in the `[extra]` front matter. Keep it short and in plain language; technical detail belongs on the build page. |
| `content/build/_index.md`, `content/build/_index.es.md` | "Build in the open" landing copy. Every section's text is in the `[extra]` front matter, except the "Build and run your own" steps, which are the Markdown body. The flow figure's `*_parts` strings are split on ` · ` and set one per line. |
| `content/blog/` | Blog posts, each as `<slug>.md` (English) and `<slug>.es.md` (Spanish). `_index.md` and `_index.es.md` sort them by date, newest first. |
| `templates/` | Tera 2 templates. `base.html` is the shared layout (including the language switcher and language detection), `index.html` is the product landing, `build.html` is the technical landing, and `components.html` holds the reusable components (logo, GitHub mark, flags, post entry, post metadata, the hero's community map illustration), which Zola registers globally. |
| `static/css/style.css` | The design system: tokens, light and dark palettes, layout, and article typography. The look is deliberately an engineering notebook, not a product template: 1px hairline rules instead of cards and shadows, 2px corners, numbered sections, and monospace only for codes, dates, specs, and status markers. |
| `static/images/concept-render.jpg` | A copy of `hardware/enclosure/prototype/concept-render.jpg`. |

## Languages

The site is in English (the default, at `/`) and Spanish (at `/es/`). A Spanish file is the English file name with `.es` before `.md`; Zola links the two as translations, and each language has its own blog index, tags (`/es/tags/`), and feeds (`/es/atom.xml`, `/es/rss.xml`).

- **UI strings** (navigation, buttons, labels, the date format) are in `config.toml`, read in templates with `trans(key="...", lang=lang)`. Add every new key to both `[translations]` and `[languages.es.translations]`: a key missing from either one fails the build.
- **Links in templates** pass `lang=lang` to `get_url`, `get_section`, and `get_taxonomy_url`, so a Spanish page links only to Spanish pages. In Markdown, link a Spanish post to another Spanish post with `@/blog/<slug>.es.md`.
- **The flag switcher** at the right of the navbar goes to the exact translation of the current page when there is one (otherwise to the other language's blog index, tag index, or home page) and stores the choice in `localStorage` as `iod_lang`.
- **Language detection:** a small script in `<head>` runs on a visitor's arrival from outside the site. If no choice is stored and the browser's first supported language (`navigator.languages`) is not the page's language, it replaces the page with its translation. It never redirects a page without an exact translation (tag pages, the 404 page), a crawler, or a visitor whose browser blocks `localStorage`. It works out the base path from the URL, so it works under `zola serve`, in production, and under a subpath.

## Waitlist

The product landing has a waitlist form (`#waitlist`). Its target is `waitlist_url` under `[extra]` in `config.toml`, which is empty for now:

- **Empty:** nothing is saved or sent. Submitting shows a notice that the form is not connected, with a link to the repository; without JavaScript the notice is always visible.
- **Set:** the form is a plain HTML `POST` to that URL, with the address in the field named by `waitlist_email_field` (`email` by default; a Google Form needs its question's `entry.<number>`).

The header button is not the waitlist but **Sign in** (**Ingreso usuarios**), which goes to the user web app at `app_url`, under `[extra]` in `config.toml`.

## Links into the app

The "Lost or found a dog?" section of the product landing (`#lost-found`) links to the app's public Lost & Found, which needs no account. The app (`backend/priv/static/lost-found.js`) reads these parameters after `app_url`:

| Link | Opens |
| --- | --- |
| `?action=lost` | The lost dog form (signed-in owners first choose which pet) |
| `?action=found` | The found dog form |
| `?view=community` | The community map and list |

`zola check` only follows links in Markdown content, not the ones templates build, so check these by hand when `app_url` or the parameters change.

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
