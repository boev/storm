# STRM runtime assets

The native dashboard includes Overview, Subscription AI, Local AI, Agents, Skills, Automation, Sessions, All settings, and Updates. Config groups Subscription AI, Local AI, and All settings; `#usage` opens Subscription AI. Overview keeps a compact usage strip. Subscription AI shows provider sign-in status, plans, usage windows, model roles, and the Main model picker; the same Main model card appears on Local AI. This directory contains first-party assets loaded by the Rust `strm` executable in [../strm](../strm/README.md): the skill catalog, OMP extensions and agents, themes, dashboard, templates, and tool lock. It is not a second installer or runtime. Configure local model servers with `local_ai` in `storm.yml`; `model` identifies one model on a llama.cpp server serving several models.

```yaml
local_ai:
  - {name: Local, url: "http://127.0.0.1:8080", runs_on: gpu}
  - {name: Routed, url: "http://127.0.0.1:8080", runs_on: gpu, model: main}
```
