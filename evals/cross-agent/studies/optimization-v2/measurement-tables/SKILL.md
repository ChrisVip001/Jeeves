---
name: measurement-tables
description: Reproduce and check calculations from supplied measurement tables when explicitly requested.
---

Work from the user's supplied tables and calibration instructions. Keep a reproducible calculation that records the chosen inputs, units and precision.

For multi-window measurements, identify which windows the reference covers and the denominator of each reported fraction. A fraction of the *observed* count attributed to an incoming contribution leaves the observed count times one minus that fraction. A transfer coefficient defined relative to *another source* has different units or a different denominator and needs its own model. Check those definitions before correcting samples and blanks. State any assumptions and flag inconsistencies.

Check the result against the given controls, keep full intermediate precision, and report uncertainty or missing data. Never infer a method from a benchmark identity.
