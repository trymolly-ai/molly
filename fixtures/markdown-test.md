# Markdown Test

All major Markdown and GitHub Flavored Markdown features in one stream.

**Contents:** [Headings](#headings) · [Text](#text-styles) · [Links & Images](#links-and-images) · [Lists](#lists) · [Code](#code) · [Tables](#tables) · [Quotes & Alerts](#blockquotes-and-alerts) · [Extras](#extras)

---

## Headings

# H1 Heading
## H2 Heading
### H3 Heading
#### H4 Heading
##### H5 Heading
###### H6 Heading

Setext style:

H1 Setext
===

H2 Setext
---

## Text Styles

Plain paragraph text. Lorem ipsum dolor sit amet, consectetur adipiscing elit. Sed do eiusmod tempor incididunt ut labore et dolore magna aliqua.

*Italic with asterisks* · _Italic with underscores_

**Bold with asterisks** · __Bold with underscores__

***Bold + Italic*** · ___Bold + Italic___

~~Strikethrough~~

`Inline code` and ``code with ` backticks `` inside

==Highlighted text== ^superscript^ ~subscript~

> A sentence with a hard line break at the end of this line.  
> Next line after `two spaces`.

Escape test: \*not italic\* \#not a heading \`not code\`

---

## Links and Images

[Link to Markdown](https://www.markdownguide.org) · [Link with title](https://www.markdownguide.org "Markdown Guide")

<https://www.example.com> · <user@example.com>

[Reference link][ref] · [Shortcut reference]

[ref]: https://www.example.com "Example"
[shortcut reference]: https://www.example.com

![Alt text for image](https://upload.wikimedia.org/wikipedia/commons/thumb/3/3f/Placeholder_view_vector.svg/800px-Placeholder_view_vector.svg.png "Placeholder image")

[![Image inside a link](https://upload.wikimedia.org/wikipedia/commons/thumb/3/3f/Placeholder_view_vector.svg/200px-Placeholder_view_vector.svg.png)](https://www.example.com)

---

## Lists

### Unordered

- Item one
- Item two
  - Nested item
  - Nested item
    - Deeply nested
- Item three

* Asterisk list
+ Plus list

### Ordered

1. First
2. Second
3. Third

1) Parenthesis style
2) Next

Start at 5, they said keep going:

5. Fifth
6. Sixth

### Task list

- [x] Completed task
- [x] Another completed task
- [ ] Incomplete task
- [ ] Task with **bold** text
  - [ ] Nested incomplete task
  - [x] Nested completed task

### Definition list (extension)

Term 1
: Definition for term 1

Term 2
: Definition for term 2

---

## Blockquotes and Alerts

> Blockquote text.
> Second line of the quote.
>
> - List inside a blockquote
> - Second item

> > Nested blockquote
> >
> > > Deeply nested blockquote

GitHub alerts:

> [!NOTE]
> Highlights information users should take into account, even when skimming.

> [!TIP]
> Optional information to help a user be more successful.

> [!IMPORTANT]
> Crucial information necessary for users to succeed.

> [!WARNING]
> Critical content demanding immediate user attention.

> [!CAUTION]
> Negative potential consequences of an action.

---

## Code

Inline: `const x = 42`

```python
def hello(name: str) -> str:
    """Greet someone."""
    greeting = f"Hello, {name}!"
    return greeting

print(hello("World"))
```

```javascript
const greet = (name) => `Hello, ${name}!`;
console.log(greet("World"));
```

```typescript
interface User {
  id: number;
  name: string;
  active?: boolean;
}

const user: User = { id: 1, name: "Chloe" };
```

```swift
struct Greeting {
    let name: String
    var message: String { "Hello, \(name)!" }
}

print(Greeting(name: "World").message)
```

```bash
#!/usr/bin/env zsh
echo "Hello, World!"
for i in 1 2 3; do
  echo "Item $i"
done
```

```json
{
  "name": "markdown-test",
  "version": "1.0.0",
  "private": true,
  "tags": ["markdown", "test", "stream"]
}
```

```html
<div class="card">
  <h2>Hello, World!</h2>
  <p>A paragraph.</p>
</div>
```

```css
.card {
  padding: 1rem;
  border-radius: 0.5rem;
  background: #111;
  color: #fff;
}
```

```diff
+ Added line
- Removed line
  Context line
```

Mermaid diagram:

```mermaid
flowchart TD
    A[Start] --> B{Decision}
    B -->|Yes| C[Do it]
    B -->|No| D[Skip it]
    C --> E[Done]
    D --> E
```

---

## Tables

| Name | Age | City | Active |
| :--- | ---: | :---: | :---: |
| Alice | 30 | New York | Yes |
| Bob | 25 | San Francisco | No |
| Carol | 41 | Chicago | Yes |
| Dave | *unknown* | `remote` | **Yes** |

| Left | Center | Right |
| :--- | :---: | ---: |
| Left-aligned | Centered | Right-aligned |
| text | text | text |

Empty cells and long content test:

| Column A | Column B | Column C |
| --- | --- | --- |
|  | This cell has a [link](https://www.example.com) inside |  |
| Very long cell content that keeps going and going to test wrapping and overflow behaviour in the table renderer | Short | Short |

---

## Horizontal Rules

Above the rule.

---

Below a `---` rule.

***

Another rule above.

___

Another rule below.

---

## Footnotes

Here is a sentence with a footnote.[^1]

Another sentence with a longer footnote.[^long]

[^1]: This is the first footnote.
[^long]: This is a longer footnote with **formatting**, a [link](https://www.example.com), and `inline code`.

---

## HTML Inside Markdown

<details>
<summary>Click to expand (details/summary)</summary>

Hidden content revealed on click. Can contain **Markdown**:

- Item one
- Item two

</details>

Keyboard shortcut: <kbd>⌘</kbd> + <kbd>K</kbd>

Small text: <small>small text</small>

<sub>Subscript HTML</sub> · <sup>Superscript HTML</sup>

<br>

Line break via `<br>` tag above.

---

## Math (extension, may or may not render)

Inline math: $E = mc^2$ and $a^2 + b^2 = c^2$

Block math:

$$
\int_{-\infty}^{\infty} e^{-x^2} \, dx = \sqrt{\pi}
$$

$$\sum_{i=1}^{n} i = \frac{n(n+1)}{2}$$

---

## Emoji & Symbols

Emoji: 😀 😂 🚀 ✅ ⚠️ 🎉 🔥

Shortcodes (extension): :smile: :rocket: :white_check_mark: :warning:

Symbols: © ® ™ € £ ¥ § ¶ † ‡ • … — – “quotes” ‘single’

Arrows: ← ↑ → ↓ ↔ ⇒ ∏ ∑ √ ∞ ≠ ≤ ≥ ± × ÷

---

## Multi-line / Mixed

> ### Heading inside a quote
>
> Paragraph inside a quote with **bold**, *italic*, and `code`.
>
> 1. Ordered item in quote
> 2. Second item

- [ ] Checklist item containing a table:

| A | B |
|---|---|
| 1 | 2 |

```text
Plain text block - no syntax highlighting
  Indented    with    spaces
	Tabbed	and	mixed
```

    Indented code block (4 spaces)
    Second line of indented code

---

## Edge Cases

Trailing spaces test:   
Line after trailing spaces paragraph.

Multiple     spaces     collapsed     into     one     in a paragraph.

Blank lines


create paragraph breaks.

Longunbreakablewordaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa

VeryLongURLTest: https://www.example.com/some/very/long/path/that/keeps/going/on/and/on/and/on/to/test/wrapping

Email autolink test plain: user@example.com

Mixed emphasis in **bold _nested italic_** and *italic **nested bold*** words.

---

End of test.