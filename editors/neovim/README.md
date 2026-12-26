# Neovim

Place the server on PATH and add this directory to Neovim's runtime path. In a source checkout, use the following in `init.lua`.

```lua
local root = vim.fn.expand("~/Projects/java-lsp")
vim.opt.runtimepath:prepend(root .. "/editors/neovim")
require("java_lsp").setup({ executable = root .. "/target/release/java-lsp" })
```

With a plugin manager that already loads this subdirectory and an installed binary, the configuration is `require("java_lsp").setup()`. The adapter uses Neovim's built-in LSP client. It adds buffer commands and leaves your global mappings alone.

- Open Java, Kotlin or Scala files normally. Buffers with the same project root share a process and send changes immediately. Root discovery also recognizes `.idea/modules.xml`, a matching standalone `.iml` file and `.vscode/settings.json`. For projects with `.project` and `.classpath`, the nearest Eclipse workspace (`.metadata`) or Git root lets sibling projects share live definitions. You can override `root_dir` with an absolute path or a function receiving the buffer number. This is useful for unconventional layouts.
- Choose local analysis when opening untrusted code. `:JavaLspTrust` allows imports and downloads for the current root. `:JavaLspOffline on`, `:JavaLspOffline off` and `:JavaLspReload` request a new import. A build script can still make its own network requests.
- Use `:JavaLspStatus` for current status. `require("java_lsp").status()` returns a status line string for the current buffer. Standard `LspProgress` events are also available.
- Run `:JavaLspExplain` to see which target and library provide the symbol at the cursor. For a class that does not resolve, try `:JavaLspExplain org.apache.spark.SparkConf`. The window shows any unresolved dependencies, conflicting source locations and other copies of the class on the classpath.
- Press `gd` to open a definition. The adapter provides a buffer-local mapping when `gd` is free and preserves existing mappings. You can also call `vim.lsp.buf.definition()`. The first jump waits for source lookup, including one trust prompt when needed. Original `.java`, `.kt` and `.scala` files open read-only with their own filetype. When sources are unavailable, a read-only Java declaration view opens instead. The same client stays attached. Press `gd` again on a type or member in the library to follow its declaration with the original project’s dependency versions. For example, from Spark’s `JavaPairRDD.partitionBy`, jump from the `Partitioner` parameter type into `Partitioner.scala`. Use `Ctrl-O` to jump back.
- Use your preferred completion provider. The built-in completion menu also supports replacing the rest of a partially typed identifier, expanding call snippets and adding imports. Select `psvm` in a class or `sout` in a method. After typing an expression, select `if` in `ready.if` or `for` in `users.for` to expand a block.
- Use `:lua vim.lsp.buf.code_action()` at an error to see quick fixes. Actions affecting other files or editing multiple ranges open a diff. On Java 16 or newer, try this on the local name in `String s = (String) value;` after an `instanceof String` check. For a new Java type, `a` creates the sibling file and opens it, `q` cancels, and `:JavaLspUndo` removes it only while the file and buffer are unchanged. Creation requires hard-link support and refuses an occupied path.
- Use `:lua vim.lsp.buf.code_action()` on `->` or `::` to preview a Java lambda or method reference conversion. Press `a` to apply, `q` to cancel or `:JavaLspUndo` to undo an applied change.
- The optional `init_options` field accepts server initialization options, for example `{ offline = true, trusted = false }`. Avoid setting `trusted = true` globally.

## Refactorings

Place the cursor on a declaration or use. Review the diff, then press `a` to apply the entire edit or `q` to cancel. Use `:JavaLspUndo` in a participating buffer to reverse the latest refactoring while its buffers and files are unchanged.

| Command | Effect |
| --- | --- |
| `:JavaLspAddMissingImports` | Preview imports for unambiguous missing classes. Use a quick fix at the name to choose between multiple candidates. |
| `:JavaLspOrganizeImports` | Preview sorted imports. In Java, remove unused imports and check code and documentation references. |
| `:JavaLspRename getDisplayName` | Rename a symbol, including linked property accesses. Neovim's standard rename also opens a preview. |
| `:JavaLspMove example.services` | Move the current source file within its source root and update affected references. |
| `:'<,'>JavaLspExtract parameter total` | Select an expression with `v` and type `:JavaLspExtract parameter total`. Neovim supplies the range. Preview the new parameter and updated callers together. Use `variable`, `constant` or `method` for other extractions. |
| `:'<,'>JavaLspExtract! parameter total` | Keep the old Java signature and have it call a new overload. Existing callers stay unchanged. |
| `:JavaLspExtractInterface Reader` | Extract the method under the cursor. On a type declaration, extract all declared public instance methods. |
| `:JavaLspExtractInterface Reader read close` | Extract all declared public instance overloads of the named methods. |
| `:JavaLspInline` | Inline a local, private constant or supported private method. |
| `:JavaLspGenerate accessors name age` | Generate missing getters and eligible setters for selected fields. Omit field names to select all instance fields. |
| `:JavaLspGenerate implement` | Implement missing abstract methods. |
| `:JavaLspGenerate override toString` | Override an inherited method. |
| `:JavaLspGenerate delegate values add(String) size` | Forward one overload and `size()` to the `values` field. Without method names, forward missing abstract methods. |
| `:JavaLspChangeSignature` | Edit the ordered parameter list as JSON. The prompt starts with the existing parameter names and zero-based indices. |
| `:JavaLspChangeSignature [1,0]` | Swap two arguments where the server can prove this is safe. |

Tab-complete the first argument of `:JavaLspGenerate`. Method names select all available overloads. For one overload, omit spaces inside the parameter list, as in `read(byte[],int,int)`.

In a parameter list, a number keeps the parameter with that original index. An object such as `{"index":0,"name":"text"}` also renames it. A new parameter requires `name`, `type` and a literal `defaultValue` written as a string of source code.

Applying Extract Interface publishes the new file and edits the original buffer. One undo reverts both if neither has changed. A move changes the file's path on disk immediately. Text edits remain in unsaved buffers. Review changed buffers and save them in your normal workflow. The move requires a saved file, an unused destination and hard-link support on the same filesystem. A stale preview must be requested again.

## Verification

Run `nvim --headless -i NONE -u NONE -l tests/tools/neovim.lua` from the repository root. The test uses a temporary project and includes Spark navigation when the Spark fixtures are present.
