# Implementation milestones

The goal is fast, reliable Java code intelligence in a single native Rust process, with live Kotlin/JVM and Scala interoperability. IntelliJ IDEA is the comparison point for everyday Java editing. The [compatibility report](docs/COMPATIBILITY.md) records the current scope of verification. The server is experimental. Passing individual workflows does not establish parity across an IDE.

## Architecture

1. **One editor session.** The protocol thread owns workspace folders, trust, versions and open overlays. Bounded workers answer interactive queries and run searches against shared immutable views. Text edits use UTF-16 positions and reuse syntax between versions. Background imports publish complete replacement views. Outdated work can be cancelled or retried.
2. **Build before cache guesses.** Discover sources and installed JDKs locally. Use trustworthy cached models immediately. Run missing or stale Maven, Gradle and sbt imports only in trusted workspaces. Track source sets, target releases, generated roots, module visibility and ordered classpaths. Keep a working view when refresh fails.
3. **Shared names, language-specific rules.** Source declarations link to JVM owners, descriptors and generated accessors. Resolve in the requesting target. Read binary members lazily and use matching dependency sources when present. Java uses Rust compiler analysis with source projections for live foreign declarations. Kotlin and Scala have native resolution paths, including their own call and inference rules.
4. **Bounded analysis.** Persist validated build models, source outlines and archive indexes. Keep unsaved views in memory. Reuse dependent queries when their inputs remain valid and replace stale views on change. Limit the number and estimated size of Java analysis sessions. Separate queues keep broad searches and diagnostics off the interactive path.
5. **Preview changes.** Compute edits against a single view. Recheck affected bindings in a temporary changed view for workspace refactorings, guard collisions and return versioned changes when supported. Refuse known unsafe transformations. The editor owns applying and undoing the edits.

## Verification by milestone

Evidence refers to the source files and commands in the [test guide](tests/README.md). M2 and M3 feed M4. M5 and M6 share the index. M7 and M8 require live semantics. M9 is the release gate. M10–M12 have independent tests while broader compatibility work continues.

| Milestone | Implemented and exercised | Main remaining checks |
| --- | --- | --- |
| M1 · Live edits | One Java getter rename updates Kotlin property syntax and Scala calls. All three buffers compile. Undo, Unicode positions, cancellation and stale versions have regressions. | Preserve these cases for every change. |
| M2 · JVM libraries | Class directories, JAR, multi-release JAR, JMOD, Java 8 runtime and `ct.sym` indexes. Generic inheritance, access, Kotlin metadata, Scala signatures, TASTy information and source navigation. Tested with competing classpaths and Spark. | Unusual compiler metadata and generated source layouts. |
| M3 · Discovery | Unmanaged, IntelliJ modules, VS Code Java projects and Eclipse workspaces, Java modules, Gradle Groovy and Kotlin DSL, composite builds and test fixtures, Maven reactors with separate main and test JDKs, linked sibling source directories and sbt BSP. Trusted clean imports, generated roots, test isolation, cached fallback, source download and offline tests. | Custom compiler launchers, plugin-defined roots and modules shared across multiple workspace folders. |
| M4 · Incremental indexing | Persistent validated outlines, models and archive caches. Open overlays survive rescans. Tests cover invalidation, damaged cache recovery, independent modules and dependent signature edits. | Stress pathological dependency graphs and very large generated sources. |
| M5 · Java | Java 8–25 compiler comparisons cover module imports, compact files, generic inference, lambdas, captures, access, records, patterns, sealed types, overloads, release APIs and definitions. Production Java sources checked in Commons Lang, Spring and a Spark application. | Expand negative cases, recovery in incomplete programs and preview feature coverage. |
| M6 · Kotlin and Scala | Kotlin 2.x and Scala 2.12/2.13 call resolution, nullability, properties, extensions, defaults, JVM annotations, objects, traits, case classes, implicits and variance. Live and compiled cases checked against all pinned compilers. | Known discrepancies remain in full library and Spark SQL sources. |
| M7 · Daily editing | Completion, auto-import, navigation, references, symbols, signature help, hierarchy, diagnostics, Java formatting, semantic tokens, hints and actions. Spark edit sessions and completion during imports. | Expand candidate ranking, code recovery and uncommon client capabilities. |
| M8 · Workspace edits | Rename, move and change signature across Java, Kotlin and Scala. Checks include overloaded and synthetic members, aliases, named arguments, overrides, conflicts, versions and file operation support. Recompile and run changed programs. | More control-flow, hierarchy and side-effect cases. Retain conservative refusals. |
| M9 · Packaging | Local archives, checksums, installation, upgrade and rollback. Multi-root and offline tests. Both ARM64 environments pass the [performance checks](docs/BENCHMARKS.md). | Native Intel Mac validation, independent native Intel Linux verification and remaining compatibility findings before public distribution. |
| M10 · Neovim | Shared root attachment, trust, progress, read-only dependency sources, refactoring previews, stale-edit checks and undo. Headless editor tests include the three-language rename and Spark navigation. | Broader editor configurations and filesystem behavior. |
| M11 · Java intelligence | Versioned IDE comparisons, flow and resource checks, quick fixes, extraction, inlining, code generation, Lombok and Spring injection navigation. Compiled and executed transformation cases. | Recheck the [daily workflows](#daily-driver-acceptance) and document differences for the pinned IDE profile. |
| M12 · Scala 3 | Version-specific syntax and resolution, metadata, givens, extensions, enums, opaque aliases, live and binary clients and cross-language renames. Scala 2 Spark checks retained. | Broader TASTy reconstruction, contextual resolution and advanced Scala 3 types. |

## Daily-driver acceptance

The release target is a developer using one server throughout a normal project session. Verify these workflows on a release build.

- Open a clean checkout, grant or decline trust, reload with changed dependencies and restart offline. Check module, scope, version and classpath order in both production and tests. A failed import must preserve useful local editing.
- Type incomplete Java, accept or cancel a completion, resolve an import, inspect a signature and navigate from a caller through multiple library declarations. Use the same classpath for each jump. Check the original source or a readable fallback.
- Edit Java, Kotlin and Scala without saving. Check navigation, completion, diagnostics and references in both directions. Recheck the Spark workloads with Scala 2.12 and 2.13. Exercise the separate Scala 3 mode.
- Rename, move, change a signature, extract, inline and generate code. Check overloads, inheritance, method references and conflicting edits. Verify version checks, preview, cancellation and undo. Recompile accepted changes and run behavior checks.
- Verify representative inspections, data flow, quick fixes, Lombok members and Spring injection against the [versioned comparison](docs/COMPATIBILITY.md#intellij-idea-comparison). Keep the recorded differences visible. New inspection families, additional frameworks and exact menu ordering are follow-up work unless a required workflow fails.
- Run the [performance checks](docs/BENCHMARKS.md), Neovim sessions and standalone installation, upgrade and rollback tests on the supported platform matrix. Report native and emulated runs separately.

Treat incorrect bindings, unsafe edits, silent stale results, trust violations and regressions in these workflows as release blockers. Track optional coverage improvements separately.

## Release decisions

Keep the native server independent of compiler or LSP workers. Build tools may use a JVM. Continue testing against independent compilers, actual editor behavior and real source trees. For every discrepancy, isolate a small input and record the expected binding, diagnostic or edit before changing the implementation.

Verify cross-language edits both without saving and against compiled dependencies. Check online and offline behavior separately. Block release on a required workflow that needs stale output or silently produces a wrong edit. Publish only verified platform and workflow claims. Linux and macOS on Intel and ARM64 are targeted. Windows, Android, Ant and Bazel are outside the current scope.
