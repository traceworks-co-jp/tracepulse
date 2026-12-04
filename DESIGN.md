# TracePulse design principles

## North star

An orderly infrastructure monitoring console helps an administrator identify
abnormal conditions, affected devices, and the next action at a glance.

## Priorities

Prevent misleading states and accidental changes first, then make status and
recovery clear, support fast comparison and operation, and finally refine
visual consistency. Decoration never takes priority over operational clarity.

## Structure and interaction

- Give each task area one primary action and separate destructive operations.
- Keep labels close to their inputs and separate unrelated fields.
- Retain useful information density and align numbers and identifiers.
- Distinguish initial, editing, loading, empty, error, and completion states.
- Distinguish unknown from normal and an empty collection from filtered results.
- Explain side effects and recovery; prevent duplicate submissions.
- Preserve navigation context and support keyboard operation and visible focus.

## Presentation and constraints

- Use semantic tokens, a four-pixel spacing scale, and restrained typography.
- Do not communicate status by color alone. Verify contrast in both themes.
- Respect reduced motion, accessible names, and Japanese and English text.
- Support narrow screens and long device names and OIDs.
- Preserve authorization, audit, save-conflict protection, existing behavior,
  enterprise integration contracts, and local, lightweight operation.
