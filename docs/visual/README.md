<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->

# Documentation illustrations

[Project home](../../README.md) · [Documentation map](../../docs/README.md)

The SVGs here are editable, repository-native conceptual diagrams, not
screenshots, output from performance measurements, or new guarantees about the
implementation. For recorded evidence and exact provenance, see
[the demo captures](../media/README.md).

| Illustration | Source-controlled technical reference |
| --- | --- |
| [Project banner](kagi-banner.svg) | [Project scope and validation boundaries](../../README.md#implementation-status) |
| [Runtime architecture](architecture.svg) | [Architecture](../ARCHITECTURE.md), [leader routing](../OPERATIONS.md#automatic-metadata-leader-routing), [route implementation](../../src/leader_routing.rs) |
| [Planner workflow](planner-flow.svg) | [Planner guide](../MONTECARLO.md), [60-bit placement implementation](../../src/placement.rs) |
| [Object write and read flow](object-flow.svg) | [Metadata consistency](../ARCHITECTURE.md#metadata-consistency), [data path](../../src/cluster.rs) |
| [Metadata quorum](quorum.svg) | [Metadata consistency](../ARCHITECTURE.md#metadata-consistency), [default demo topology](../../deploy/demo/topology.json) |
| [Disposable demo](demo-lifecycle.svg) | [Demo guide](../../deploy/demo/README.md), [demo entry point](../../scripts/kagi-demo) |
| [Operations/task progress](operations-progress.svg) | [Cluster console API and task record semantics](../CONSOLE-CLUSTER-API.md#progress) |

The diagrams use the same navy, teal, lavender and amber palette, with labels,
symbols and text in addition to color. Each has an SVG title/description and
Markdown alternative text; the linked technical prose provides full context.
The banner has an optional single four-second accent transition, with static
content and a reduced-motion override. No animation is necessary to read a
warning, and no diagram uses external styles, fonts, resources, scripts or
tracking. Renderers that ignore SVG CSS still display the entire warning.
