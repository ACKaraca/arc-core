# 0019. Opt-in usage data through one module

- Status: Accepted
- Issue: [arc-core#228](https://github.com/ACKaraca/arc-core/issues/228)

## Context

The maintainers do not know which parts of the applications are used, where people give up and which
systems matter. The suite collects nothing by default, and that stays: usage data is opt-in only.
Every product would need the same question, the same counting and the same care for privacy.

## Decision

- One module of `arc-app`, `telemetry`, does all of it; a product passes the address of its receiver
  and reports what only it knows, such as the kind of a view.
- Two levels, basic and advanced, both off by default. Each application asks once and has a random
  identifier of its own.
- The data is a daily summary of counts, not a stream of events. It is made on the computer, can be
  read there, and is small enough that a receiver of a few lines and one table can hold it.
- Names come from the program: registered commands, error codes, fixed words. There is no call that
  takes free text, so no caller can send it by mistake.
- The state is one per process instead of a handle in every signature: a report from any place costs
  one lock, and nothing when the data is not allowed.
- The address of the receiver is given when the application is built. Builds from the source have
  none and show neither the question nor the settings.
- The form of the summary has a version (`schema`) and is documented in
  [usage-data.md](../usage-data.md). A new field needs a change there and in the receiver, which
  refuses unknown fields; a new kind of data needs the question to be asked again.

## Consequences

- The amount of memory and the exact version of the graphics driver are not in the summary: the first
  needs a system call the workspace does not allow, the second helps to recognize a computer.
- The last day of a person who never comes back is known only as far as the first summary tells.
- A person can send false summaries: the address is public. The receiver limits requests and
  validates every field; the numbers are an estimate, not an account.

## Alternatives considered

- **An analytics service with a client library.** Rejected: it brings a stream of events, a third
  party and code the workspace does not review, for a small daily table.
- **Sending with the crash reports (CORE-APP-017).** Kept apart: a report holds more about one moment
  and needs a consent of its own each time.
