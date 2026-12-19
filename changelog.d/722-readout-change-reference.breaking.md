- **abi:** a readout's change in the shell's View gains a fourth field, `since`: the bar
  before, the previous session's close or a day before. A shell built before this change no
  longer decodes View and must rebuild (#722, ADR 0064).
- **view:** `Readout::new` takes the `ChangeSince` its change is measured from (#722).
