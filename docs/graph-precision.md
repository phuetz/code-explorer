# Static graph evidence

Symbol selectors in CLI and MCP use case-sensitive names, qualified names
(`Type.member`, `file:member`) or exact IDs. Ambiguous names return all candidates;
use a candidate ID to select an overload, interface, implementation or test.
Search (`query`, `search_code`) remains a discovery surface, not an identity selector.

`context` includes confidence and resolution evidence on relationships.
Interface CALLS target the declared contract. Method IMPLEMENTS edges describe
structural dispatch candidates, not additional direct callers of the implementation.
`dispatchesTo` keeps these separate and includes detected DI registrations.
Confidence numbers describe resolution heuristics, not calibrated probabilities.

C# resolves file namespaces, inheritance, declared/constructed receivers and local
initializers returned by generic contracts. An explicit summary for the external
Ardalis.Specification repository contract is labelled `library-summary` with
confidence 0.75. It does not claim to have read the external assembly. Unsupported
or ambiguous return types remain unresolved. Python member calls require receiver
or module evidence; an unknown object is not assigned to a same-named method.
Python's legacy IDs can still merge homonymous methods in the same file; the
receiver resolver does not repair those declaration identities.

Liveness is static: `referenced`, `entry-point`, or `unknown`, with a reason.
A zero incoming count never establishes dead or safely removable code.
The legacy `isDeadCandidate` flag is cleared on reanalysis. Older indexes need
`analyze --force` to regenerate evidence. Instrumentation presence and runtime
execution coverage are different; runtime coverage remains unknown here.

Call cycle findings are strongly connected components. Their sorted node members
are not an execution path. Edges retain provenance and confidence; reversed method
IMPLEMENTS relationships appear as possible DISPATCHES_TO edges. This can expose
possible cycles without claiming that runtime dispatch takes every candidate.
Severity describes component size only, not operational risk or deletion advice.
