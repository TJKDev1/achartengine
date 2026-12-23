- **desktop:** a View that takes longer than 16 ms, as on a busy machine, no longer stops the
  shell or panel. The host logs it, and stops only a View that runs for 2 s, naming the deadline
  in the log (#843, ADR 0063, ADR 0064).
