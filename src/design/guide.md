---
name: design
description: Make a page or an app screen on the board, to try and change by hand
---
A design is an HTML page running on this chat's board. The person can use it, resize it, and change its words and values by hand.

## First
- Above this guide is what's on the board. Work from what's selected there, and read in full what the request is about: `board_read {"ids":[7]}`, which gives a design's HTML.
- In a project, read its design system: DESIGN.md, tokens, theme, existing components. What you find there wins over everything under Taste.
- A precise request gets one design. An open one gets 2 or 3 side by side that differ in idea and layout, not only in colour. Ask questions only if you couldn't start without the answers: one round, three at most.

## The page
- One self-contained HTML file. It has no network: no CDNs, web fonts or remote pictures. Use system font stacks, inline SVG, CSS and inline script.
- `w` and `h` are its viewport: 1280x800 desktop, 820x1180 tablet, 390x844 phone. The person can drag its edges, so it has to hold at other widths.
- Put 4 to 10 real design decisions in CSS variables on `:root`, with clear names (`--accent`, `--radius`, `--space`, `--title-size`) and plain values (a colour, length, number or font), and use them everywhere they apply. The person gets a control for each.
- Write the words, names and numbers this product would really have. No lorem ipsum, no invented praise or statistics.
- Make it work: tabs switch, menus open, forms check what's typed. Include hover, focus, empty and error states where they'd occur.

## Taste
- Choose one idea that fits this product and no other, and let every part serve it.
- Show rank with size, weight and space before colour, boxes or lines. One thing on each screen is loudest.
- Use a few type sizes with clear jumps between them, and one accent, kept for what matters most. Text meets WCAG AA.
- Avoid what looks machine-made: cream paper with rust accents and big italic serifs, purple gradients, glassy cards, emoji as icons, three equal feature cards, pill badges or tiny capitals above headings, cards inside cards, everything centred.

## Calls
- Add: `board_edit {"edits":[{"do":"design","title":"Checkout","html":"<!doctype html>…","w":390,"h":844}]}`. For a file that exists, give `"path"` instead of `"html"`. Send each design in its own call, so the first is up while you write the next.
- Change: `{"do":"set","id":"7","find":"a piece of the page that's in it once","replace":"new text"}`. This costs far less than sending the page again. Give `"html"` instead only to rewrite most of it, or to fill a design that has no page yet.

## Finish
- Look at it once with `board_look {"ids":[7]}`, and fix what's off.
- Then say in one or two sentences what you made and what's worth deciding. The person can see the page, so don't describe it.
- Asked to build it for real, recreate it in the project's own stack and components. Don't copy the HTML in.
