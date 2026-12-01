Make a 10-second whiteboard explainer on a 1920×1080 canvas with a warm paper background (F6F3EC), ink 1F2A44, faint grid D9D3C4 and an accent E4572E, all as palette colours. The chart must be ONE drawing resource on ONE drawing layer that BUILDS in steps, not one layer per shape. Lay it out in canvas pixels (an invisible rect from [0,0] to [1920,1080] as its bounds): an x axis from [300,940] to [1680,940] and a y axis from [300,940] to [300,300], both 6 px ink with an arrow at the end; four faint 2 px grid lines across the chart; a 12 px accent growth curve (a pen shape of about 25 points rising slowly, then steeply, from near the origin to about [1580,430]); a filled accent dot on the curve's end; and a 5 px ink ring around that dot. The build's anchors: `axes` at 0.3 s, `curve` 1.0 s after it, `peak` 1.8 s after that, `focus` 1.0 s after that. Its steps: the axes wipe in at `axes` (0.6 s); the grid fades in 0.4 s later (0.5 s); the curve DRAWS ON as if by pen at `curve` (the `draw` transition, 1.6 s); the dot scales in at `peak` (0.35 s); at `focus` the grid fades out as the ring fades in (0.5 s). Hold the finished picture 2 s. The drawing layer runs the whole 10 s and sets its own anchor `curve` to 2.0 s, so the curve starts later than the drawing's default without touching the drawing. Captions, top-left, revealed word by word: the bold title 'Weekly releases' from 0.2 s; under it in the accent colour 'Users grow with every one.' from 3.4 s; and at the bottom from 6.8 s 'One drawing, five steps, re-timed by its layer.'

Text to use, in order:
- Weekly releases
- Users grow with every one.
- One drawing, five steps, re-timed by its layer.


Use the PromoShot skill and the PromoShot MCP tools for this. Work in the
current folder: the media is in `resources/`. Write the project as a
`.promo` folder named `out.promo` here (copy the media you use into its
`Resources/`), validate it, inspect it, render a contact sheet of a few
moments, and render the video. Do not ask questions; make sensible choices.
