# NexaCompress Responsible Use & Anti-Abuse Policy

| | |
|---|---|
| **Status** | Active (`0.9.0`) |
| **Scope** | NexaCompress Core, Library, CLI, HTTP Service, and GUI |

## 1. Purpose

NexaCompress is designed as a lossless data compression and transformation engine. Its primary purpose is to improve storage and bandwidth efficiency while preserving data integrity and system stability.

NexaCompress must not be designed or operated as a data-locking, destructive file-processing, or unauthorized data manipulation tool.

## 2. Core Security Principles

- User data ownership and control must be preserved.
- Source files must not be silently deleted or overwritten.
- Encryption must never occur without explicit authorization and transparent security design.
- All file operations must respect filesystem permissions and configured access boundaries.
- Resource consumption must remain subject to enforceable limits.
- Data integrity must be verified before committing output.
- Failed operations must not leave source data unnecessarily exposed to loss.

## 3. Prohibited Behaviors in Official Implementations

Official NexaCompress components must not implement:

- Silent encryption or unauthorized file locking.
- Hidden destructive file operations.
- Unauthorized mass deletion or modification of source files.
- Filesystem access beyond explicitly authorized boundaries.
- Automatic execution of extracted content.
- Concealed processing intended to evade user or administrator awareness.

## 4. Security Requirements

All official components must implement appropriate safeguards for:

- Authentication and authorization.
- Input and path validation.
- Resource and workload limits.
- Integrity verification.
- Safe temporary-file handling.
- Failure recovery.
- Audit logging.
- Secure handling of untrusted NXC streams.

## 5. Encryption Policy

Any future encryption capability must be explicitly documented and designed for legitimate confidentiality and authenticated data protection.

Encryption keys must remain under authorized user or administrator control. Recovery procedures and key-management requirements must be documented.

## 6. Transparency and Accountability

Operations must expose meaningful status, errors, and results. Security-relevant activities must be auditable without unnecessarily exposing sensitive user data.

## 7. Scope and Limitations

This policy governs official NexaCompress implementations. It cannot guarantee that independently modified forks or third-party integrations will follow these requirements.

NexaCompress security controls complement, but do not replace, backups, access control, redundancy, endpoint protection, and disaster recovery.

## 8. Security Commitment

NexaCompress prioritizes efficiency, data integrity, system stability, and user control.

Efficient by design. Safe by default. Lossless by principle.
