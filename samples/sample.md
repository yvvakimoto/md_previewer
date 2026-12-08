# Markdown Previewer

Welcome to the **Markdown Previewer** with Mermaid support!!

## Features

- Real-time markdown preview
- Mermaid diagram rendering
- GitHub-flavored markdown support
- Syntax highlighting for code blocks
- Clean, responsive interface

## Text Formatting

You can make text **bold**, *italic*, or ***both***. You can also use ~~strikethrough~~.

## Lists

### Unordered List
- Item 1
- Item 2
  - Nested item 2.1
  - Nested item 2.2
- Item 3

### Ordered List
1. First item
2. Second item
   - 子要素は 3 スペースでマーカー直後のカラムに揃える (CommonMark / GFM 規約)
   - エディタ側の Tab はこの幅にスナップする
3. Third item

### Ordered List (2-digit markers)
8. eighth
9. ninth
10. tenth
    - 2 桁マーカー配下は 4 スペース字下げ

### Task List
チェックボックスはクリックで付け外しでき、このファイルに書き戻されます。

- [x] 完了したタスク
- [ ] 未完了のタスク
- [ ] もう一つのタスク

### Definition List
Markdown
: A lightweight markup language for formatting plain text.

WebView2
: Microsoft's Chromium-based embeddable browser control.
: Used here to render the preview on Windows.

## Code

Inline code: `const x = 42;`

Inline code containing a fence marker: `` ` ```lang ` ``

Code block:
```javascript
function greet(name) {
    console.log(`Hello, ${name}!`);
}

greet("World");
```

## Blockquote

> This is a blockquote.
> It can span multiple lines.

## Table

| Feature | Supported |
|---------|-----------|
| Markdown | ✓ |
| Mermaid | ✓ |
| Live Preview | ✓ |

## Links and Images

[Visit GitHub](https://github.com)

![Test Image](images/test.png)

Overwrite `images/test.png` with another picture and the preview updates on its own — referenced images, videos and data files are watched like the document itself. `F5` / `Ctrl+R` reloads everything by hand.

### Image sizing (Obsidian-style pipe syntax)

Width only — `![alt|200](path)`:

![Test Image|200](images/test.png)

Width × height — `![alt|200x120](path)`:

![Test Image|200x120](images/test.png)

Height only — `![alt|x80](path)`:

![Test Image|x80](images/test.png)

Scale factor — `![alt|@0.25](path)`:

![Test Image|@0.25](images/test.png)

## Mermaid Diagrams

### Flowchart
```mermaid
graph TD
    A[Start] --> B{Is it working?}
    B -->|Yes| C[Great!]
    B -->|No| D[Debug]
    D --> B
    C --> E[End]
```

### Layout engine — ELK by default

Diagrams are laid out by **ELK** unless the block says otherwise. Right-click a
diagram → **Layout** to switch this one block to an ELK node-placement strategy or
to the classic **dagre** layout; the choice is written into the block's front
matter, like this:

```mermaid
---
config:
  layout: dagre
---
graph TD
    A[Start] --> B{Is it working?}
    B -->|Yes| C[Great!]
    B -->|No| D[Debug]
    D --> B
    C --> E[End]
```

### Sequence Diagram
```mermaid
sequenceDiagram
    participant User
    participant App
    participant Server
    User->>App: Type markdown
    App->>App: Parse markdown
    App->>App: Render preview
    App->>User: Display result
```

### Pie Chart
```mermaid
pie title Technologies
    "Rust" : 40
    "HTML" : 30
    "JavaScript" : 30
```

### Energy flow — open it in the inspector

Right-click this chart and choose **Open in inspector…**: click a node to see its
edges and in/out balance, Shift+click a second node for every path between them,
`U` / `D` for everything upstream / downstream. Export with `X` → HTML and the
same inspector opens from the **Inspector** button on the chart.

```mermaid
flowchart LR
    Grid[Grid] -->|120 kW| Inv(Inverter)
    PV[Solar PV] -->|80 kW| Inv
    Bat[(Battery)] -->|15 kW| Inv
    Grid -->|30 kW| HP{Heat pump}
    Inv -->|190 kW| Bus[DC bus]
    Inv -->|25 kW| Loss1[Conversion loss]
    Bus -->|150 kW| Load[Plant load]
    Bus -->|40 kW| Chg[Battery charge]
    HP -->|90 kW| Heat[Process heat]
    Amb[Ambient air] -.->|40 kW| HP
    Load -->|20 kW| Waste[Waste heat]
    Waste -.->|20 kW| HP
```

## Horizontal Rule

---

### Hyperlink

- [Math](./math.md)
- [Syntax highlighting](./syntax.md)
- [Kataskeve（平面幾何）diagrams](./kataskeve.md)
- [Kataskeve3D（立体幾何）diagrams](./kataskeve3d.md)
- [日本語ファイル名テスト](./日本語ファイル.md)

### Footnote

これは脚注の例です[^1]。
[^1]: ここが脚注の内容です。

## That's it!

Enjoy using the Markdown Previewer!

