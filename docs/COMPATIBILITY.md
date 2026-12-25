# Compatibility and known gaps

This is a local verification snapshot for version 0.1.0. The evidence covers specific inputs. A clean compiler comparison for one program cannot certify a whole language. Run the [test guide](../tests/README.md) to reproduce the checks. The [milestone report](../ROADMAP.md) links them to the release plan.

## Runtime and project setup

| Environment | Evidence | Limits |
| --- | --- | --- |
| macOS ARM64 | Build, stdio suite, install, upgrade, rollback, headless Neovim and [benchmark](BENCHMARKS.md) | Ad hoc signing only |
| Linux ARM64 | Ubuntu 24.04 guest, musl build, stdio, installation and isolated offline benchmark | Virtualized hardware |
| Linux x86_64 | musl build and Linux execution under QEMU user emulation | Native hardware unverified |
| macOS x86_64 | Cross-build, Mach-O and signature checks | Execution unverified |
| Neovim | 0.10.4, 0.11.5, 0.12.0 and 0.13.0. Shared unsaved buffers, trust, progress, previews, undo and Spark navigation | Single-file moves use hard links within a filesystem |
| Gradle | 9.7.1. Groovy and Kotlin DSL fixtures, toolchains, sibling and nested composite builds, transitive source dependencies, test fixtures, generated roots, partial classpaths and local repository sources | Arbitrary plugin and composite build behavior needs wider testing |
| Maven | 3.9.9. Effective POMs, quiet and profile-based reactors with in-tree and sibling modules, compiler executions, extra sources, runtime and test dependencies, test JARs and module-specific source downloads with custom caches | Plugin-specific generated roots and dynamic build profiles may need a refresh or override |
| sbt | 1.10.7 with and without a BSP descriptor. Java and Scala classpaths, project dependencies, separate compiler options for main and test, and cached restart | Offline startup depends on preinstalled build tools and cached dependencies |

A single-file editor session uses the available platform APIs and open files. Supply a workspace root for disk indexing and automatic build discovery. Incomplete imports can leave dependency errors hidden. Check `javaLsp/projectModel` and retry after fixing the build. The server does not run arbitrary annotation processors while editing. Existing generated roots can be indexed.

Disk scans have safeguards for very deep trees, source counts above 80,000, total source size over 224 MiB and files over 2 MiB. A Java semantic view can become partial at 512 reachable source inputs or 3 MiB. This may limit diagnostic and reference coverage even when names are in the workspace index. Check `includeAnalysis` in the [protocol guide](PROTOCOL.md). Cache budgets are separate from total process RSS.

## Language checks

| Subject | Sample and outcome |
| --- | --- |
| Java 8–25 | Compared release-specific Java APIs, JVM descriptors, inferred types, overloads, definition locations and diagnostics against `javac`. A JDK 25 sweep with `--release` matched 21,341 bindings and 587 negative programs. Separate version-specific JDK runs exercised each release. |
| Java archives | Competing versions, multi-release manifests, generic members and nested constructors checked against compiler output. |
| Dependency navigation | Headless Neovim opened Java, Scala and Kotlin declarations on the first `gd`, including an unmanaged Spark 4.2.1 distribution. Source bytes were checked against classifiers on cold and offline runs. Unavailable sources opened read-only Java outlines. |
| Kotlin/JVM | 2.0.21, 2.1.21, 2.2.21, 2.3.21 and 2.4.0. Separate language settings 2.2, 2.3 and 2.4 with compiler 2.4.0. Source and binary call fixtures matched 2,970 bindings and 730 diagnostic cases. |
| Scala | 2.12.20, 2.13.18, 3.3.6 and 3.7.3. Source and binary fixtures matched 2,608 bindings and 808 diagnostic cases. Separate Scala 3 fixtures exercise enums, opaque aliases, extensions, givens and renames. |
| Java with Kotlin or Scala | 336 Java binding checks against live declarations and generated JARs. Thirteen edits across six unsaved buffers included interface extraction followed by a signature change and a move. Programs compiled and produced matching results before and after the edits for 20 compiler pairings. |
| Spark SQL | 3.5.6 on Scala 2.12 and 2.13, 4.0.0 on Scala 2.13. 76 selected calls and 11 diagnostic cases per classpath, plus mixed editing, source navigation and a local job. |

### Whole-project tests

The pinned [Commons Lang 3.17.0](https://github.com/apache/commons-lang/tree/29ccc7665f3bc5d84155a3092ab2209a053324e6) and [Spring Framework 6.2.3](https://github.com/spring-projects/spring-framework/tree/debd312d506a16e9337a647af9093a58cf3adaed) runs compare production Java code against compiler transcripts. The second pass covers types, fields, variables, constructors and type parameters. Locations and signature details are checked at applicable sites.

| Code | Source files | Calls and method references | Second pass | Differences |
| --- | --- | --- | --- | --- |
| Commons Lang | 249 | 9,002 | 39,596 | 0 |
| Spring, 23 modules | 5,117 | 120,441 | 498,257 | 0 |
| Additional unmanaged Java Spark project | 14 | 1,215 | 2,439 | 0 |

An independent syntax scan exercised 12,706 files from Commons Lang, Spring, the Kotlin and Scala libraries and three Spark SQL source sets. It reported no parse errors in these inputs. Semantic analysis has **known discrepancies**.

The Kotlin compiler's FIR checker and `scalac` provide typed references, including inferred arguments. Each replay asks the Rust server for the type and, where the compiler supplied a source location, the definition. The Kotlin run checks all 380 Kotlin files, including 24,592 local references whose definitions all matched. The comparison normalizes JVM boxing, mapped collection names and variance. The standard-library replay matched all Kotlin types after the compiler expanded aliases. Before expansion the four uses of `kotlin.time.ValueTimeMarkReading` differed from its underlying `Long`. The table keeps these spelling differences visible. Missing types count separately. Counts can overlap. Diagnostic counts cover the Kotlin and Scala sources in the comparison. Some differences involve compiler-generated owners and representation of aliases. Review each difference before classifying it.

| Project | Sites | Missing type | Different type | Different definition / checked | Error diagnostics |
| --- | --- | --- | --- | --- | --- |
| Kotlin library 2.4.0 | 47,068 | 0 | 4 | 0 / 40,245 | 0 |
| Scala library 2.13.18 | 30,080 | 572 | 1,863 | 1,119 / 25,143 | 593 |
| Spark SQL 3.5.6, Scala 2.12 | 55,667 | 890 | 1,819 | 213 / 24,164 | 401 |
| Spark SQL 3.5.6, Scala 2.13 | 54,845 | 770 | 1,719 | 151 / 23,388 | 434 |
| Spark SQL 4.0.0, Scala 2.13 | 66,468 | 1,424 | 2,149 | 397 / 26,865 | 832 |

A separate check of local declaration locations covered 29,208 references in the Scala library and 31,994, 29,948 and 36,471 in the three Spark SQL builds. All 127,621 locations matched the identifier check. Scala 2.12 assigns 27 of these references to the opening parenthesis of a tuple with one named binder. The structural check uses the location of that name in the declaration, while the default report keeps the compiler's original position. This check covers navigation only.

Full compiler equivalence remains open. Areas of uncertainty include implicit conversions, higher-kinded and path-dependent types, complex overloads, macros, custom compiler plugins, generated APIs and full Scala 3 TASTy interpretation.

## IntelliJ IDEA comparison

The comparison uses IntelliJ IDEA Community Edition 2025.2.6.6, build `IC-252.28539.187` on Linux ARM64 with JDK 21. The checkout records the inspection profile at `tests/idea/Profile.xml`, the enabled plugin list in `tests/idea/editor/plugins.txt`, and observations in `tests/idea/expected.json`, `tests/idea/commons.json`, `tests/idea/spring-core.json`, `tests/idea/editor/expected.tsv` and `tests/idea/editor/repairs.tsv`. The editor probe loads a temporary test plugin. No IDE code runs inside the server.

| Workflow | Passing evidence | Gaps and exceptions |
| --- | --- | --- |
| Completion | 130 of 133 prefix-filtered label sets match exactly. 21 accepted insertions compile and run, including edits in the middle of identifiers. | Three intentional differences. Array completion excludes inaccessible `finalize`. A bound method reference excludes the static method `List.copyOf`, which `javac` rejects through an instance. Type completion excludes unavailable, inaccessible and disabled preview APIs. Of 83 qualified type observations, 36 remain after compiler checks. The complete order and presentation remain unverified. |
| Smart Completion | 67 of 74 first groups exactly matched the IDE's prefix-filtered Smart Completion labels. All 127 promoted candidates compiled in the fixture. The cases include overloaded arguments, generic receivers, switches, lambdas, bound and unbound method references, checked exceptions and constructors. | In four cases `javac` rejects six IDE choices. They involve an unexported JDK package, an integer as a condition, comparison of a boolean and an integer, and single-argument `List<String>.add` calls with integers. In three cases the IDE suggested nothing. The two String cast operands, an implicit constructor reference and an array constructor reference all compiled. The server retains basic proposals after the compatible group. |
| Class body completion | Matched 19 of 23 IntelliJ declaration presentations. Compiled all 18 generated bodies and ran behavior checks. Separate editor cases cover records, enum declarations, anonymous classes, existing return types and access modifiers. | Completion after `@Override` adds an implementation where the probe showed none. The other three differences are a generic method bound, a vararg type missing from the IDE presentation and a different suggested parameter name. |
| Flow and inspections | Matched all 56 findings in `Checks.java`, `Bounds.java`, `Flow.java` and `Guards.java` by code, severity and range. Includes aliases, unboxing, integer bounds, character searches, type-use annotations, source contracts and null-aware switches. | One extra warning. An executed test confirms a null dereference after a field mutation in `Guards.java` at line 87. Interprocedural analysis, arbitrary contracts and exceptions remain limited. |
| Java library calls | Matched all 92 findings in `Calls.java`. Covers Optional factories and nulls, equality, arrays, regular expressions, erased collection arguments, method references and ignored return values. | Result checks cover selected APIs. Receiver narrowing is limited to known flow facts. A guard for a mutable value can become invalid across calls. |
| Commons Lang 3.17.0 | Matched all 31 findings by file, code, severity and range across 249 production files. With JetBrains annotations 13.0 or 23.0.0, matched 27 more nullability findings for a total of 58. Compiled all 16 or 43 preferred edits for each classpath. | Nineteen enabled inspections, isolated source tree and JDK 21. Loop analysis tracks up to 64 locals, 24 paths and five visits before discarding uncertain facts. |
| Spring Core 6.2.3 | Matched 48 of 53 findings across 726 production files with published dependencies. Compiled all 26 preferred edits. | Five IDE-only findings. Three refer to a writer returned through `this` or a shared Netty allocator. One reports an IDE analysis limit. Another flags a discarded result when the caller uses reflection to check for a method by catching `NoSuchMethodException`. The server also warns on a helper that can return null and on repeated calls to a nullable getter. The latter can be redundant for a stable receiver. |
| Resource ownership | Four of six IntelliJ findings in `Leaks.java` match exactly. Both tools also flag an ignored `read` result. The script checks the seven resource differences separately. | IntelliJ flags two returned resources which the caller closes. The server flags five additional cases involving a borrowed argument, conditional or early exits, a reader and a scanner. |
| Compiler and unresolved reference fixes | Matched 206 of 247 registered actions in `Repairs.java`. Compiled all 222 proposed edits with `javac --release 21` and ran 114 behavior checks. Compiled and ran 39 additional edits across Java 8, 11, 14, 17 and 21, including collection operations and exhaustive switches. | The 41 omissions include unsafe casts, inaccessible APIs, invalid edits and separate interactive refactorings. The test names each exception, normalizes titles and splits the static import chooser into individual alternatives. It also checks 12 additional repairs. |
| Inspection fixes | 22 editor observations. All 90 preferred edits across six fixtures compiled together and passed runtime assertions. | The full intention catalog, wording and action order remain unverified. |
| Refactoring conflicts | Three IDE rename decisions matched. Eight signature changes compiled and ran on Java 8, 11, 17 and 21. Tests cover side effects, unboxing, field capture, bound and unbound method references, constructor references, overload capture and accidental overrides. Mixed-language edits include Java callers with side effects and Java varargs calls with Kotlin and Scala spread arguments. | Moves are within one source root. Complex evaluation order, unresolved references, reflection and dynamic names may prevent or escape verification. |
| Javadoc links | JDK 21 `DocTrees` on Commons Lang identified 5,544 resolvable type, type parameter and member references. The server matched 5,538 individually and included the compiler target among the alternatives for six overloaded names. Additional checks open original Java, Kotlin and Scala sources in Neovim. Cross-file rename and signature changes from a link passed compilation and doclint for five Java releases. | The comparison excludes unresolved references and package targets. Complex multiline signatures and links to modules aren't covered. |
| Javadoc parameter tags | Definition, references, rename, signature edits, hover and signature help on Java 11, 17, 21, 23 and 25. Original and changed sources passed JDK 25 compilation and doclint. Includes Markdown comments on Java 23 and 25. | Existing attached tags only. No generated prose for new parameters. |
| Extract, inline, generate | 28 independent transformations, generic interface extraction and eleven generator cases checked with Java 8, 11, 17 and 21. Includes private constants, multiple uses, argument order, unboxing, parameter mutation, string identity, checked exceptions, generic interface defaults and overload-specific delegation. | Restricted selections and method bodies. Comparison uses compiler and behavior tests. |
| Lombok | Matched 71 Java call targets and descriptors against Lombok 1.18.48 before and after ten live renames. Includes field prefixes, fluent accessors, class, record, constructor and static factory builders, defaults, singular collections and maps. Kotlin and Scala callers ran in all 20 version pairs. | Partial annotations and configuration. Custom builder bodies, unusual inflections, `@SuperBuilder` and user processors need generated output. |
| Spring | Matched 46 injection and lookup targets against a running 6.2.3 context before and after four renames. Includes qualifiers, aliases, primary and fallback, `@Resource`, generic collections, providers and typed bean lookups. Rejected renames that switched injected targets. | Static approximation. Dynamic configuration, runtime conditions, XML and framework-specific IDE plugins remain outside this comparison. |

The inspection engine reads [Spring method defaults](https://docs.spring.io/spring-framework/docs/6.2.3/javadoc-api/org/springframework/lang/NonNullApi.html), [field defaults](https://docs.spring.io/spring-framework/docs/6.2.3/javadoc-api/org/springframework/lang/NonNullFields.html), selected [JSpecify scopes](https://jspecify.dev/docs/user-guide/) and [JVM type-use annotation paths](https://docs.oracle.com/javase/specs/jvms/se25/html/jvms-4.html#jvms-4.7.20). It recognizes leading [`Objects.requireNonNull`](https://docs.oracle.com/en/java/javase/21/docs/api/java.base/java/util/Objects.html) calls in [bytecode](https://docs.oracle.com/javase/specs/jvms/se25/html/jvms-6.html) without executing dependencies. Conditional checks and methods with exception handlers are excluded from this inference. Nullability contracts, interprocedural evaluation and path merging remain approximate. A quick fix can change behavior, especially when it introduces a null check. Review edits before applying them.

The editor tests target Java code intelligence. There is no general claim of IntelliJ parity. Keep independent builds and tests as the final check for refactorings, particularly across public APIs and dynamic frameworks.
