# Spec Delta

## ADDED Requirements

### Requirement: SES-26 Dates of offers and Welcomes
An offer or Welcome SHALL carry a signed creation time and be valid for 12 weeks from then. The receiver MUST refuse one that is expired or dated more than 1 hour ahead of its own clock, change nothing, and tell the user. A side whose own waiting offer or Welcome expires MUST delete it and its keys, close the start command, report that both users must run start again, and continue any old session, with an update or commit that waited there. Supports INV-2, INV-3, INV-5.

#### Scenario: Clock wrong by two hours
- **WHEN** an offer is dated 2 hours ahead of A's clock
- **THEN** A refuses it, keeps its state, and reports that one of the clocks is wrong and by how much they differ

#### Scenario: Small difference
- **WHEN** an offer or Welcome is dated 59 minutes ahead of the receiver's clock
- **THEN** it is accepted

#### Scenario: Offer never answered
- **WHEN** 12 weeks have passed since B made its waiting offer
- **THEN** B stops sending it, deletes its private keys, keeps any old session, and reports `expired`

#### Scenario: Update waiting when start was run
- **WHEN** B's update had not been answered when B's user ran start, and B's offer then expires
- **THEN** B sends that same update again in the old session and makes no second one for the same epoch

#### Scenario: Old offer replayed after months
- **WHEN** the server delivers an offer that was made 13 weeks ago
- **THEN** A refuses it and does not announce it to the user

### Requirement: SES-27 Repeating start
Running start while an offer or Welcome is waiting SHALL resend it, except in these cases. If it is dated more than 1 hour ahead of the sender's own clock, or is an offer more than 10 minutes old, or a Welcome and A's PSK has changed since, then B MUST make a new offer dated by its present clock, and A MUST answer the same offer again with a new Welcome that replaces the old one. The start command still allows only one session. Supports INV-2.

#### Scenario: PSK corrected on A
- **WHEN** B refused A's Welcome because A had no PSK, and A's user adds the file and runs start again
- **THEN** A answers the same offer with a new Welcome that uses the PSK, and B accepts it

#### Scenario: PSK corrected on B
- **WHEN** B refused A's Welcome because B had no PSK, and B's user adds the file
- **THEN** B accepts the same Welcome when it arrives again

#### Scenario: Clock corrected on B
- **WHEN** B made its offer while its clock was a year ahead, and B's user corrects the clock and runs start again
- **THEN** B replaces the offer by one with the correct date, and A accepts it

#### Scenario: B's offer is older than one already answered
- **WHEN** B lost its session state, its clock went back 5 minutes, A refuses B's new offer as older than one already answered, and B's user runs start again more than 10 minutes later
- **THEN** B replaces the offer by one with its present date, and A answers it

#### Scenario: Start repeated without a reason
- **WHEN** A's user runs start again while an unchanged Welcome is waiting
- **THEN** A sends the same Welcome again and creates no second one

## MODIFIED Requirements

### Requirement: SES-5 Consent from both users
A session, first or replacement, SHALL be created only after both users have run the start command. On each side, one start command SHALL allow at most one session to be installed there, and stays open until that happens or its offer or Welcome expires (SES-26). Receiving a message MUST NOT count as consent. Supports INV-2.

#### Scenario: Only B's user has started
- **WHEN** a valid offer from B arrives and A's user has not run start
- **THEN** A reports that B wants a new session, keeps its state, and sends nothing

#### Scenario: Only A's user has started
- **WHEN** A's user runs start and no offer has arrived
- **THEN** A sends nothing, waits, and reports that B's user must run start too

#### Scenario: Offer replayed after the session is installed
- **WHEN** an old offer from B is replayed while A has a session and no open start command
- **THEN** A keeps its session and sends no Welcome

#### Scenario: B starts again before A has a confirmation
- **WHEN** A has answered an offer, B's confirmation has not arrived, and B's user runs start again
- **THEN** A answers the newer offer without another command, and installs one session for its one start command

### Requirement: SES-6 Offer
When B's user runs start, B SHALL send an offer: an MLS KeyPackage signed by its identity key and carrying a signed creation time later than that of any earlier offer it remembers. Running start again while an offer is waiting MUST resend the same offer, except as SES-27 says. Supports INV-2, INV-3.

#### Scenario: Start repeated
- **WHEN** B's user runs start twice within 10 minutes and before a Welcome arrives
- **THEN** B sends the same offer again and creates no second one

### Requirement: SES-7 Newest offer wins
While A has an open start command, it SHALL answer an offer that is newer, by its creation time, than every offer it has answered before, and MUST ignore any other, except as SES-27 says or if its answer to that same offer expired. A newer offer MUST replace an unconfirmed Welcome. Supports INV-2, INV-5.

#### Scenario: Old offer replayed first
- **WHEN** an old offer is replayed to A before B's current offer arrives
- **THEN** A may answer the old one, and replaces that answer when the current offer arrives

#### Scenario: Old offer replayed afterwards
- **WHEN** A is answering B's current offer and an older one is replayed
- **THEN** A ignores the older one

#### Scenario: B's clock moved backwards
- **WHEN** an offer is not newer than the newest one A has answered and is not identical to it
- **THEN** A ignores it and reports that B's offer is older than one already answered

#### Scenario: Answer expired
- **WHEN** A's Welcome expired, A's user runs start again, and B still sends the offer that A had answered
- **THEN** A answers it with a new Welcome

#### Scenario: Offer arrives before the user agrees
- **WHEN** a valid offer arrived and A's user runs start afterwards
- **THEN** A answers that offer at once, without waiting for B to send it again

### Requirement: SES-9 Optional pre-shared key
If a PSK is configured, the session SHALL include it through MLS's external PSK mechanism, and B MUST refuse a Welcome that omits it. If none is configured, B MUST refuse a Welcome that names one. The PSK is the file `psk` in the state directory and MUST be exactly 64 lowercase hexadecimal digits, with an optional newline. Its public ID MUST NOT be derived from it. Supports INV-2.

#### Scenario: PSK on B only
- **WHEN** B has a PSK and receives a Welcome that names none
- **THEN** B refuses it and reports that A has no PSK configured

#### Scenario: PSK on A only
- **WHEN** B has no PSK and receives a Welcome that names one
- **THEN** B refuses it and reports that a PSK is required

#### Scenario: Different PSKs
- **WHEN** both sides have a PSK but the values differ
- **THEN** B refuses the Welcome, reports a possible PSK mismatch, and no session is installed

#### Scenario: Passphrase instead of a key
- **WHEN** the file `psk` contains anything but 64 lowercase hexadecimal digits and the user runs start
- **THEN** the helper refuses, sends nothing, and reports what the file must contain

#### Scenario: PSK changed during a session
- **WHEN** the file `psk` is changed or removed while a session is active
- **THEN** the session goes on, and the change takes effect when a session is started again

### Requirement: SES-16 Reliable control messages
An offer, Welcome, update proposal or commit SHALL be stored as exact bytes and resent unchanged until authenticated proof of receipt arrives: a valid Welcome, B's first message in the new session, A's commit, or B's first message in the new epoch, respectively. Only that proof, the user running start, or expiry (SES-26) SHALL end the resending. Supports INV-3, INV-4.

#### Scenario: Commit lost
- **WHEN** A's commit is lost
- **THEN** A resends the same bytes until it authenticates a message from B in the new epoch

#### Scenario: Forged confirmation
- **WHEN** a forged message claims that the commit arrived
- **THEN** A rejects it and keeps resending

### Requirement: SES-18 Stale update proposal
A SHALL ignore an update proposal from an epoch other than its current one. When B accepts a commit that does not include its waiting proposal, B MUST discard that proposal and make a new one in the new epoch. B MUST NOT discard a waiting proposal for any other reason, except that a new session replaces the old one. While a start is open the proposal is kept but not sent (SES-26). Supports INV-2.

#### Scenario: Commit and proposal cross
- **WHEN** A commits on its own while B's proposal is on its way
- **THEN** B accepts the commit, proposes again in the new epoch, and both sides end in the same epoch
