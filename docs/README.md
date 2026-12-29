<!-- SPDX-License-Identifier: CC-BY-NC-SA-4.0 -->

# Kagi documentation

[Project home](../README.md) · [Getting started](#get-started) · [Architecture](#design-and-placement) · [Operations](#operate) · [Security](#security-and-identity) · [Validation](#build-test-and-audit) · [Wiki map](#wiki-map)

[![Runtime architecture: requests, metadata consensus and fragment storage](visual/architecture.svg)](ARCHITECTURE.md)

This directory is the reference for Kagi **0.0.2** in the current checkout, not a guarantee
that every optional device or platform is supported in production. Use the
[implementation status](../README.md#implementation-status) and
[design boundaries](../README.md#design-boundaries) when evaluating Kagi.

## Get started

| Reference | Use it to |
|---|---|
| [Disposable demo](../deploy/demo/README.md) | Build and exercise a real, isolated seven-node lab; clean it up safely. |
| [Command manuals](man/README.md) | Look up binary and helper-script options. |
| [Configuration](CONFIGURATION.md) | Check exact configuration fields, transport and topology settings. |
| [Demo captures](media/README.md) · [Still images](media/stills/README.md) | Review actual lab evidence and provenance without requiring a local runtime. |

## Design and placement

| Reference | Use it to |
|---|---|
| [Architecture](ARCHITECTURE.md) | Understand keyspaces, failure domains, Raft, data protection and recovery. |
| [Monte Carlo](MONTECARLO.md) | Generate and inspect topology plans, modeled risk and geometry. |
| [SysML](SYSML.md) | Work with architecture models and validation/exchange tooling. |
| [LRC](LRC.md) | Understand the LRC implementation and its limits. |
| [Code map](CODEMAP.md) | Locate the implementation of each subsystem. |
| [Documentation illustrations](visual/README.md) | Locate editable architecture and workflow diagrams and their technical references. |

## Operate

| Reference | Use it to |
|---|---|
| [Operations](OPERATIONS.md) | Configure admissions, capacity, quorum, routing and maintenance. |
| [Web console](WEB-CONSOLE.md) | Navigate operational views and observe actual task state. |
| [Console cluster API](CONSOLE-CLUSTER-API.md) · [Object console API](CONSOLE_OBJECTS.md) | Use authenticated administrative and object operations. |
| [S3 compatibility](S3.md) | Check the implemented S3 subset and client requirements. |
| [VM lab and Kubernetes CSI](../deploy/kubernetes/csi/README.md) | Understand supported experimental storage deployment paths. |
| [Scheduling](SCHEDULING.md) | Configure explicit process scheduling. |
| [Acceleration](ACCELERATION.md) | Select supported execution paths and verify hardware prerequisites. |

## Security and identity

| Reference | Use it to |
|---|---|
| [Security notes](SECURITY.md) | Understand authentication, confidentiality and trust boundaries. |
| [Security policy](SECURITY-POLICY.md) | Configure supported monitoring and policy enforcement. |
| [At-rest key rotation](AT-REST-ROTATION.md) | Understand key generations and operational prerequisites. |
| [Directory-backed identity](DIRECTORY-IDENTITY.md) | Configure external identity lookup and authorization. |

## Build, test and audit

| Reference | Use it to |
|---|---|
| [Testing](TESTING.md) | Run tests and coverage checks. |
| [Hardware validation](HARDWARE-VALIDATION.md) | Distinguish portable tests from required device-specific evidence. |
| [Security validation](SECURITY-VALIDATION.md) | Review testing and validation boundaries. |
| [Build validation](../BUILD-VALIDATION.md) | Read historical validation evidence. |
| [Changelog](../CHANGELOG.md) | Track source changes. |
| [Upstream credits](UPSTREAM-CREDITS.md) · [Third-party notices](../THIRD-PARTY-NOTICES.md) | Find attribution and licensing exceptions. |

## Wiki map

The [Kagi wiki](https://github.com/ckcameron/kagi-object-store/wiki) offers seven
guided topic pages. The [README documentation and wiki map](../README.md#documentation-and-wiki-map)
links to each alongside its current source-controlled reference.

> [!CAUTION]
> The lab's topology labels model failure domains on one machine. A passing
> disposable demo or simulation is not a physical durability, throughput or
> production-readiness guarantee.
