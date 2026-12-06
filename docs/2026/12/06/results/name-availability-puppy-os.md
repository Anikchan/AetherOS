# Name availability check: "Puppy OS"

- Date: 2026-12-06
- Request: rename AetherOS to "Puppy OS" and use a puppy-face icon, but only
  if the name is available and no other OS already uses it.
- Result: **NOT available / not unique. The rename was not performed.**

## What exists already

| Name | What it is | Status | Source |
| --- | --- | --- | --- |
| Puppy Linux | A family of lightweight Linux distributions, first released 2003, still actively maintained (TrixiePup64 2606, June 2026). Uses the "Puppy" name and its own logo. | Active, widely known | <https://puppylinux.com/>, <https://en.wikipedia.org/wiki/Puppy_Linux> |
| The Puppy Operating System (`egranata/puppy`) | A hobby operating system for 32-bit Intel PCs, open source since 2018. Its README literally titles it "The Puppy Operating System". | Active on GitHub | <https://github.com/egranata/puppy> |
| PuppyOS | A historical tiny OS / live-USB distribution name (puppyos.com), documented since 2006. | Historical | <https://twiki.org/cgi-bin/view/Codev/PuppyOS> |
| PuppyRus | A Russian-localised derivative explicitly described as "based on Puppy OS". | Active on SourceForge | <https://sourceforge.net/projects/puppy-rus> |

## Why this blocks the rename

1. At least **two** live operating systems already use the name: Puppy Linux
   (a whole distribution family) and `egranata/puppy` ("The Puppy Operating
   System").
2. "Puppy" is the established brand of the Puppy Linux family. Using
   "Puppy OS" for a different Linux desktop would be confusing and would tread
   on the Puppy Linux project's name/logo. The Wikimedia Commons logo credit
   (`afgs, puppylinux.com`) shows the mark is in active use.
3. The requested condition — "no other OS available as such" — is therefore
   false.

## Consequence

- No code, package, image, crate or document was renamed.
- The AetherOS name and `aether-` prefix (ADR-012) remain in place.
- A puppy-face icon cannot reuse the Puppy Linux logo (trademark); any icon
  would have to be an original drawing.
- A different, unique name must be chosen before any rename work starts.

## Suggested next step

The owner should pick a name that is not already an OS. Candidates should be
checked for an existing OS, a GitHub project and a trademark before use.
