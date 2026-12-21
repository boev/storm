---
name: dash-design
description: Design or review Storm AI’s own dashboard, charts and mockups. Do not apply Storm branding to other projects.
license: Apache-2.0
metadata:
  category: storm
  tags: dashboard,design
---
# Storm dashboard design

1. **Form first.** Pick the question and its answer before colour. One figure or visual per region, aligned on fine rules. No generic rounded cards. Use labels, values, actions and real errors, not explanatory prose.
2. **Identity.** Trace `controller/lib/banner.txt` as a crisp STRM AI wordmark in the header, never a terminal screenshot. Use its S for the tab and compact layouts. Set titles and big numbers in wide Archivo, labels in regular Archivo, monospace only for commands.
3. **Colour last.** Black ground, soft white `#e6edf5` ink, one accent: Storm blue `#2f8bff` (`#005dc9` on light). Use one labelled sun/moon button to switch backgrounds. No purple or pure white. Pair states with words or marks.
4. **Show relationships.** Draw one arc per provider window, filled by usage. Label both “% used” and “% left” and show the reset time. Connect the orchestrator to roles; show model, effort and sign-in state. Plot live and finished sessions on one time axis. Give skills version badges and labelled credibility meters, updates a status pill. Directly label charts; expose exact values without hover.
5. **Show the command.** Put the exact CLI beside each product action and show the result in “What this did”. Mark proposals and sample data. Mockups must never execute commands. In Config lead with changes; put defaults behind “Show all”.
6. **Check the surface.** Inspect both backgrounds at 1440 and 390 px. Test keyboard focus, touch, theme switching and results. No sideways scroll, clipped labels or colour-only meaning. Capture both widths for review.
