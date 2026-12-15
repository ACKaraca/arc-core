# 0018. IFC schema tables generated from the published EXPRESS schemas

- Status: Accepted
- Issue: [arc-core#112](https://github.com/ACKaraca/arc-core/issues/112)

## Context

`arc-io-ifc` reads the STEP physical file into a generic model of instances, records and parameters
and knows no schema: it accepts any entity name and never checks attribute counts, types,
enumeration values, the positions of derived attributes, inverse attributes or the EXPRESS rules.
The typed views and the geometry evaluator use attribute positions written by hand, the writer emits
IFC4 only, and nothing that was read can be written back. Complete support of IFC2X3 TC1, IFC4 ADD2
TC1 and IFC4X3 ADD2 means 653, 776 and 876 entities with 1320, 1491 and 1644 explicit attributes, 365,
679 and 779 WHERE and global rules and 38, 47 and 48 functions
([ifc-schema-support.md](../architecture/ifc-schema-support.md#schema-size)). That cannot be kept
correct by hand.

The schemas are published by buildingSMART International as EXPRESS (ISO 10303-11) text. The IFC4X3
release is published under CC BY-ND 4.0; the IFC2X3 and IFC4 release pages state non-commercial
terms (CC BY-NC-ND 4.0). None of these licenses is on the suite allowlist
([dependency policy](https://github.com/ACKaraca/arc-suite/blob/main/docs/engineering/dependency-policy.md)),
which allows data and specification assets under conditions that only the IFC4X3 release meets (see
Licensing).

`technology-baseline.md` names a third-party crate behind `arc-io-ifc`; the crate specification and
the code build the reader in the crate. This decision settles that difference.

## Decision

- `cargo xtask ifc-schema` parses the published EXPRESS schemas of IFC2X3 TC1, IFC4 ADD2 TC1 and
  IFC4X3 ADD2 and generates compact static tables under `crates/arc-io-ifc/src/schema/generated/`:
  entities (supertype, abstract flag, explicit attributes with type,
  optionality and aggregate bounds, derived re-declarations, inverse attributes), defined,
  enumeration and select types, and in a later step the WHERE rules, global rules and functions as
  expression trees. The tables are data; no Rust type is generated per entity.
- The schema source files are not stored in any Arc repository. The generator reads them from a
  directory the maintainer supplies, verifies each against a pinned BLAKE3 digest and never
  downloads. Every generated file carries the attribution the publication asks for. Only the IFC4X3
  table is checked in; the IFC4 and IFC2X3 tables are generated on the builder's machine and are
  never committed or distributed (see Licensing).
- A build that has no tables for an IFC4 or IFC2X3 file reads it through the IFC4X3 tables, which
  extend IFC4 and share most entities and attributes. The mapping is not exact, so a record is read
  through it only when its entity is declared in IFC4X3 and its values have the layout IFC4X3
  declares; every other record is kept as a generic instance, and every place where the mapping is
  not exact is reported with a stable code. Conformance results obtained this way say so and hold
  for IFC4X3: its `WHERE` rules may differ from those of IFC4 or IFC2X3, and they are not claimed
  to be the file's own. A build that has the file's own tables uses them.
- A schema-aware layer over the generic model resolves attributes by name, tests supertypes and
  builds inverse indexes. The views, the geometry evaluator and the writer use it instead of
  positions written by hand.
- A conformance checker reports, per rule, whether it passed, failed or was not evaluated, at three
  levels: instance structure, inverse cardinalities and uniqueness, WHERE and global rules through a
  bounded interpreter. A rule that is not evaluated is never reported as passed.
- Every file the writer produces passes the structure level by construction; the writer gains the
  schema choice IFC4, IFC4X3 ADD2 or IFC2X3.
- The reader keeps the byte span of each instance. A serializer writes unmodified instances
  byte-identical to their source and changed or new instances in the canonical form, so foreign
  content survives a round trip.
- IfcOpenShell stays an out-of-process oracle outside the gate: schema and rule validation of every
  written file, comparison of the generated tables, and geometry comparison.

## Licensing

Only the IFC4X3 ADD2 tables are stored in the repository, under CC BY-ND 4.0, the license of the
published IFC 4.3 release (published as ISO 16739-1:2024), as the dependency policy for data and
specification assets allows: with the attribution, license notice and source kept and the schema text
unmodified, the file is a generated lookup table. Generating a table is a format change of the
published schema, not a derivative work; the maintainer has accepted this interpretation. The
source, commit, path and hashes are in `THIRD_PARTY_NOTICES.md`.

The IFC2X3 TC1 and IFC4 ADD2 TC1 release pages state non-commercial terms (CC BY-NC-ND 4.0), which
the policy does not accept. Their tables are never committed or distributed: they are generated
locally from the schema files the builder obtains, and git ignores them. A distributed build has no
tables for those schemas and reads their files through the IFC4X3 tables, with the limits reported
as described under Decision.

## Consequences

- Completeness becomes checkable: the tables are compared with an independent reader, every written
  file is validated, and the loss report counts what is not yet evaluated.
- Products migrate to new public items of `arc-io-ifc` (the schema module, findings, the edit API,
  the schema option of the writer); the existing generic model stays.
- A schema revision is a regeneration plus review of the table diff.
- The generator, the EXPRESS parser and the rule interpreter must be maintained; the interpreter
  runs under the caller's limits.
- `technology-baseline.md` lists `arc-io-ifc` as built in the crate once this decision is accepted.
- A distributed build reads an IFC4 or IFC2X3 file with fewer typed views than a build with the
  file's own tables: entities IFC4X3 lacks and IFC2X3 records of another layout are kept as generic
  instances, and each is reported. A local build with the tables is exact and unchanged.

## Alternatives considered

- **One generated Rust type per entity.** About 2300 types over three schemas, long compile times and
  a larger WebAssembly build, and the generic model is still needed to preserve unknown content.
- **Wrapping a third-party IFC crate.** Usable only unmodified under its license, does not cover the
  rules, and does not follow the suite's limits model.
- **Parsing EXPRESS at run time.** Ships the schema text with every build, adds hostile-input
  surface and does not remove the license question.
- **Tables written by hand.** No proof of completeness.

## Reopen when

Written consent for IFC2X3 and IFC4 allows their tables to be stored, or buildingSMART publishes the
schemas under a license on the allowlist (the source files could then be stored in the repository
and the fallback would no longer be needed).

## Amendment: only the IFC4X3 table is stored; IFC4 and IFC2X3 are read through it

The first text said in Context that the IFC2X3 and IFC4 notices allow translation with attribution,
in Decision that every table is checked in, and in Licensing that the IFC2X3 and IFC4 tables stay
local; the three disagreed. The IFC2X3 and IFC4 pages state CC BY-NC-ND, so only the IFC4X3 table is
stored, and Context, Decision and Licensing now say so. The added consequence is the fallback of
Decision: a distributed build reads IFC4 and IFC2X3 files through the IFC4X3 tables and reports what
does not map. The status is unchanged.
