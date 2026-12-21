# Board setup

Use the [strm-setup skill](../../controller/catalog/skills/strm-setup/SKILL.md) for the reviewed plan/apply flow. The private repository must have a `.strm/team.yml` on its default branch naming the exact Project title and listing the signed-in GitHub account. Setup reads that file; it never creates or overwrites it.

After apply, run `strm board verify` and `strm board status` to check the lane mapping and confirm pickup is paused. Do not start or enable pickup as part of setup.
