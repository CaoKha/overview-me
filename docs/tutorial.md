# Tutorial: read an overview

This tutorial walks through the PR overviews of two of overview-me's own PRs: #169, which refuses references to blank lines, and #85, which shows a box's files as a folder tree beside the code. Every overview page works the same way.

## 1. Make an overview

In Claude Code, on the branch you want to understand, name the skill ("use pr-overview") or run its command:

```
/overview-me:pr-overview
```

The same command maps uncommitted work. Use `/overview-me:codebase-overview` for a map of the whole repo, or `/overview-me:feature-overview` to trace one feature. In pi, the commands are `/skill:pr-overview`, `/skill:codebase-overview` and `/skill:feature-overview`.

Claude reads the diff and the code, then writes the change map, the picture, the example, the flow diagrams and the walk through them. The overview-me CLI checks the map and citations against git and renders the page. In Claude Code the page opens as a private Claude artifact; in pi and other agents it opens as an HTML file in your browser.

## 2. Find your way

The page opens with one sentence on what the change does, the same story as a row of icons, and one real example: an input, what came out before, and what comes out now. The header shows what the page covers: the commits it compares and the number of stops (pieces of changed code).

The parts to look things up in, such as Read order, start closed. Click a title to open one.

On a wide screen, **On this page** on the left lists the sections and marks the one you are reading. Click a name to jump to it; a closed section opens. On a narrow screen the same list is a bar at the top.

![The top of a PR overview: the header facts, the opening sentence, its picture and the example cards](images/page-dark.png)

## 3. Walk through the flow

**How it works** draws the code as boxes and arrows, with a walk above the diagram. Click **Next** (or press the right arrow key) to go one step further: the step's box is filled, and the way you came stays lit. The last step says what comes out.

The buttons above the step choose what to walk through. **Version** switches between how the code ran before the change and how it runs now. The other rows are conditions the code tests, such as whether the cited line is blank.

Each box says what a piece of code does, with its symbol below, in a lane. Each lane is named for a part of the system, such as `billing`. A changed box shows a chip such as `N1`, the stop's id throughout the page.

- A box with a solid border is changed by the branch, a green one is new, a red dashed one is removed, and a grey dashed one is unchanged code the change calls or is called by.
- Hover a box (or tab to it) to trace its links: its arrows and the boxes at their other end light up, and the rest fades.

![The last step of the walk through PR #169's After flow: the box that refuses a blank line is filled, and the outcome shows](images/flow-hover.png)

## 4. Open a box

Click a box to open its panel. The Before flow opens a panel on the left; the After flow opens one on the right. Each title bar has a **Before** or **After** tag. You can keep both panels open while you switch **Version**. Opening another box replaces only that side's panel.

The panel shows the box's note, then its files: a list on the left and the selected file's code on the right, like a pull request's file list. Each folder's full path sits on one row, with its files under it, so a deep folder takes no more room than a shallow one. Each file appears once in the list, with the number of ranges the box cites in it. The first file opens with the panel; click another file to show it. A box with one file shows only the code. The panel shows each file by its name: click the name to switch to its full path and back.

In a PR or change overview, the panel head has a **Show all changed files** button. It turns the list into a folder tree and adds the change's other files to it, muted, so you can see where the box's files sit among everything the change touches. Folders that hold none of the box's files start closed, and each changed file shows its git status letter (`A`, `M`, `D`, `R`). When the commit is pushed, click a muted file to open it on the forge. When the change has no other files, as in a codebase overview, a box with several files has a **Show folder tree** button instead. The page remembers the choice for every box.

The code shows every cited range of the file in one view, scrolled to the cited lines, which are highlighted. A `⋯ N lines not embedded ⋯` row stands for the lines between two ranges. In a removed box the cited lines are red with a `−`; in an added box they are green with a `+`. The ranges beside the path are links: click one to scroll the code to its first line. Resize the panel to see more code. Drag the bar between the tree and the code to make the tree wider or narrower, or focus the bar and use the arrow keys. Double-click the bar to go back to the default width. The page remembers the width for every box. Above the code:

- The copy icon puts the file's path on your clipboard, ready for your editor's file search.
- The arrow icon opens the file's first range on GitHub at the commit the page describes.

In a Before box changed by the branch, the code is a unified diff of the base code against the head code. Removed lines are red, with a `−` and the base line number. Added lines are green, with a `+` and the head line number. If the page holds both whole files, the diff covers the whole file and scrolls to the cited lines. Otherwise it compares only the cited lines. If the head code is missing or the diff is too large, the panel shows plain base code.

Under the files, **Arrows come from these references** lists each arrow of the box with the files and lines of the imports or calls behind it. Click a line number to open that line's code under the reference, without leaving the file above; click it again to close it.

![PR #169's overview with both panels open: the diff of the changed citation_problem in the Before panel, and the new nameless_line in the After panel](images/before-after-panels.png)

![A close-up of the Before diff, with red removed lines and green added lines](images/preview-diff.png)

The wrap icon in the panel's title bar wraps long lines in every preview. The page remembers this choice.

Drag a panel by its title to move it, and drag any edge or corner to resize it. Each panel remembers its own size and place. Double-click the title to reset its place, or an edge to reset that dimension. Click a panel to bring it to the front.

Click the × icon or click the box again to close only its panel. Escape closes the panel that has focus. If focus is in neither panel, Escape closes both.

## 5. Preview code from the text

Every `path:line` in the text has an eye button next to it. Click it to open the file in a code panel, scrolled to the cited lines. A code link in a Before step opens in the Before panel. All other code links open in the After panel. Opening a link replaces only that side's panel.

The preview also finds that code in the flow. The boxes that hold those lines get a yellow ring, and the panel lists them under **In the flow**. Click one to scroll to its box; the walk switches to that side if needed. Click the eye again, or the × icon, to close the preview and clear the rings. The title bar also has a copy icon for the `path:line`, the wrap icon and an arrow icon that opens the lines on GitHub. In a PR or change overview it also has the **Show all changed files** button: the change's files appear in a folder tree beside the code, as in a box's panel, with the previewed file selected.

If the panel covers the box you are looking for, drag the panel aside or make it narrower.

![The code panel opened from a step of the walk through PR #169's After flow, with the box that holds the code ringed](images/preview-highlight.png)

## 6. Read in order

**Read order**, at the end of a PR overview, lists every stop in the order to read it: the few places that hold the decisions first, then the rest under Skim. Click an id to open its files, as a click on its box in the flow does.

## 7. Map a codebase

A codebase overview draws the whole repo as modules and how they call each other. Its walk goes through the main flows, one at a time. Hover a module to trace it, click it for its folder and entry points. PR overviews reuse its module names as lane names.

![The codebase overview of overview-me itself in dark mode, one step into the walk of its PR flow](images/architecture.png)

The **Modules** table names every module. The **Features** table lists what users can do and the entry points behind each feature. Ask feature-overview how one of those features works to get a single flow. Each box opens the function, handler or store at that stop.

## 8. Light, dark and phone

The page follows your system light or dark mode, and a button in its header switches between light and dark. The palette menu beside it switches the color palette: Catppuccin Macchiato on first open, or Plain, Catppuccin, Catppuccin Frappe, Dracula, Gruvbox, Nord, One Dark, Rose Pine, Rose Pine Moon, Solarized or Tokyo Night, plus any you add with `--theme`; see [DESIGN.md](../DESIGN.md#palettes) to write one. The page remembers both choices. On a phone, the sections bar sits at the top and panels open as a bottom sheet you can drag taller or shorter. Only one sheet shows at a time; opening either side closes the other.

![The palette menu in light mode, with Catppuccin Macchiato selected and every built-in palette swatch listed](images/theming-light.png)

![The same page in dark mode, using the Dracula palette](images/theming-dark.png)

| Light | Phone |
| --- | --- |
| ![The top of the page in light mode](images/page-light.png) | ![The top of the page on a phone](images/phone.png) |
