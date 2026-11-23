# How the frontend split was built

The sequence reduced the risk of losing GUI behavior while putting it
behind a process boundary. It is useful when considering another extraction
or a different implementation behind the same protocol.
[Architecture and rationale](README.md)

## Implementation sequence

| Step | Why it came in that order |
|---|---|
| 0. Link and run a minimal core | Prove the actual headless dependency boundary before refactoring. The first spike identified media, generated options, and ran a real mux. |
| 1. Capture configuration and option behavior | Establish a reference using the existing serializer and option builder. A corpus survives changes to the eventual RPC design. |
| 2. Exercise identification and defaults | Drive the real add path with controlled input. The corpus substitutes a fake mkvmerge executable, avoiding an upstream hook solely for injecting identification JSON. |
| 3. Compare tree operations with Qt | Goldens of the new mirror can establish regression stability. Use the actual Qt models to establish agreement with Qt. |
| 4. Verify the job handoff | Test both directions needed for queue interoperability. Use controlled child processes for timing and failures, and the real Qt GUI to verify the handoff. |
| 5. Move configuration policy behind the boundary | Return the decision to the caller and pass in external facts such as existing destinations. Keep choices about prompts and selection in the frontend. Compare behavior before and after each extraction. |
| 6. Build a real client | Exercise state updates, Undo, and notifications through the public interface. A functioning TUI exposed gaps that configuration snapshots alone could miss. |

The core and TUI now use the [documented RPC contract](protocol.md).
The [testing guide](testing.md) explains which checks to run after an
upstream merge. The [TUI architecture notes](../../tui-rust/ARCHITECTURE.md)
cover how to reuse this work for another frontend.

The original plan, including its tentative RPC sketch, is available in Git at
`git show b44d1e70c:doc/frontend-decoupling/plan.md`.
