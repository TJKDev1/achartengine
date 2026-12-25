# 0106: The host itself trades for real

- Status: accepted, amended by [ADR 0107](0107-one-account-for-all-markets.md) (an account has several markets, and
  the app's own paper broker is no plugin)
- Date: 2026-12-24
- Issue: #1011
- Changed on 2026-12-24, before it was built: Cancel all is the panic button and concerns every
  account, while the app is locked only opening orders can be cancelled, and a sale takes no more of
  a stop than it needs
- Work: #990, #1089, #1090, #1013, #1091, #217 and #1092, in that order
- Amends: [ADR 0026](0026-secrets.md) (plugins no longer sign),
  [ADR 0104](0104-where-a-plugins-keys-go.md) (a key has no kind, and an exchange's keys belong to
  the host), [ADR 0022](0022-http-host-calls.md), [ADR 0024](0024-websocket-connections.md) and
  [ADR 0025](0025-server-sent-events.md) (what a plugin reaches on an exchange's servers),
  [ADR 0031](0031-order-ports-and-arming.md) (who may be a live broker, and what the end of arming
  does) and [ADR 0049](0049-resting-orders-stops-and-cancels.md) (names, lifetimes, and which orders
  a reset cancels)

## Context

A broker plugin builds its own requests, and the host signs whatever bytes the plugin gives it
([ADR 0026](0026-secrets.md)). [ADR 0104](0104-where-a-plugins-keys-go.md) makes sure the signature
goes to a server the user approved. The gate of [ADR 0031](0031-order-ports-and-arming.md) decides
which orders reach the broker. After that the plugin is free: it can sign a withdrawal, an order in
another market, or one ten times the size.

The exchanges' own interfaces make this worse. Kraken, the first one we want, reads a price of `+5%`
as relative to the market, has flags that change what the size means, takes orders that start later,
and gives out a token with which a WebSocket connection places orders without any signature.

A plugin doesn't even need the host's signature. It can compute one itself, with a key the user was
asked to paste into its settings.

## Options

1. **The host reads the plugin's request** as the exchange would, and compares it with the order.
   Everything the exchange understands has to be understood the same way, for good. A field the
   exchange adds later is a hole.
2. **The host writes the request**, and a broker plugin says when to send it and works out the fills
   from the answer. The plugin can't change an order. It can still hold one back, keep a cancel for
   itself, or say that an order was placed or ended when it wasn't, and whatever believes it, a
   strategy or the host, then does the wrong thing with real money.
3. **The host trades itself.** A live broker is a node of the host, not a plugin.

Under each of them an app needs code for every exchange, which knows how its orders are written and
signed. So a broker plugin alone never makes an exchange tradable, and under option 2 it adds
nothing but the risk.

## Decision

Option 3. The words opening, closing, resting and ended order, and stop, are those of
[ADR 0105](0105-orders-placed-by-hand.md#terms). The one principle behind the rules below: an opening
order has to pass every check, and a closing order is held up as little as possible, since refusing
it can cost the user more than letting it through.

### Exchanges

An app brings an `Exchange` for each one it supports: Rust code behind a trait of the host, compiled
into the app. It isn't a file or a download, so changing it takes an app release. It names its
domains and gives:

- its markets and prices, read from public endpoints: each market's id, base, quote and venue, the
  steps and minimums of its sizes and prices, and the best bid and ask;
- its keys: their names, and which is sent and which signs;
- how to place, change and cancel an order, how long an order may live, and whether it can hold a
  stop together with the order it protects;
- how to read the balances, the resting and the ended orders, and what the key is allowed to do;
- what an answer means: placed, refused with a reason, or unknown;
- how to sign a request, how to log in to its private feed, and what time its clock says.

It returns a request as one of its listed endpoints, each a method and a path, and a list of named
fields with exact decimals. The host encodes the fields once, and signs and sends the same bytes. A
signed request carries the headers the `Exchange` names and no others. No redirect is followed. The
host refuses

- an endpoint that isn't listed;
- a field given twice;
- a path with a percent sign;
- a path with one of the words `withdraw`, `deposit`, `transfer`, `address`, `subaccount`, `earn`,
  `stake` or `allocate`, in any case, even if it is listed.

A test network is an exchange of its own, and one that trades on the real books isn't a test
network. No domain belongs to two exchanges.

**Switching an exchange off.** An exchange is part of the app, so the user can switch it off but not
remove it. The host first lists what would be left there: positions, resting orders, orders whose
outcome is unknown, stops that only the app holds, and orders that would fill without a stop. Then
it stops the exchange's live brokers as when [the app quits](#arming-locking-and-stopping): a
strategy's opening orders are cancelled and the others stay.

The exchange is off once every cancel is confirmed and no outcome is unknown, or once the user
accepts what is left. Until then it is being switched off, which is saved and goes on after a
restart. While it is off, the host uses none of its keys, and Cancel all says that it doesn't reach
it. Plugins still reach only its public endpoints. Switching it on again works
as a start does: nothing is armed, and opening orders a strategy left there are cancelled first.

### Plugins

**An exchange's domains are closed to plugins.** This covers every host and port under them,
whatever a plugin's `net` grant says, except the methods, endpoints and feeds the `Exchange` lists
as public. Names are compared in lower case and without a dot at the end. Only listed headers pass,
no secret goes in, and a feed that takes a login isn't public. So a plugin can't trade there with a
key the user pasted into its settings, or get the user's IP address locked out with made-up keys. It
can still pass a pasted key on to a server of its own, which nothing here can stop.

**No plugin is a live broker.** The host refuses an orders input on a plugin that asks for `net` or
`user-hosts`, where ADR 0031 gave it a gate. Only the host's own broker has an input that needs
`orders-live`.

**No plugin gets an exchange's keys.** They are saved apart from the keys of plugins, and no name in
a manifest refers to one. No plugin can have an entry on one, and the secrets calls never read one.
A plugin that declares the same name has a key of its own, which starts out empty.

**No plugin signs.** A manifest can no longer ask for a signing key, and the Sign use leaves the
secrets calls. The Insert use stays for servers that belong to no exchange. There the host can't
check what a plugin does with a token, and the entry screen says so.

### The live broker and its account

[ADR 0107](0107-one-account-for-all-markets.md) lets an account have several markets. Its table under "What
differs between paper and live" says how the rules below that speak of one market hold then.

A live broker is a native node with the ports of ADR 0105, one for each account and market.
Strategies, tickets and paper brokers stay plugins. What the live broker writes to its outputs comes
from what the host read at the exchange. After a start, and after the private feed dropped, it reads
the resting orders and the balances before it takes a new order.

The user sets up an account on a screen of the host: the exchange, the saved keys and the market.
The account keeps a fingerprint of the key. If the key's value changes, trading on the account stops
until the user sets it up again. The host reads what the key may do at setup and each time a
strategy is armed, and refuses one that may withdraw or change withdrawal addresses, or whose rights
it couldn't read. Where the exchange has no way to ask, it says so at setup.

Accounts and limits are the app's own data. Workspaces, presets, share files and the developer
channel hold none of it. The limits are kept with the key in the operating system's store.

### The checks

The host checks an order before it sends it. If a check fails, the order is refused with the reason.

1. **Fresh.** The order passed its gate at most 10 seconds ago by both clocks: one that doesn't go
   back and counts time asleep, and the wall clock.
2. **Armed.** The broker has been armed without a break since then.
3. **Unlocked.** The app isn't locked. It starts out locked. A cancel isn't an order, and [has rules
   of its own](#cancelling-and-the-lock).
4. **Not sent before.** No order with its name was ever sent. A second row with a name that was used
   is dropped with a line in the log, since an answer would be read as the first one's.
5. **Its market.** The market is the one of the account, with the same id, base, quote and venue as
   at setup, and nothing is borrowed.
6. **Its steps.** The size and prices fit the market's steps, and the size its minimum. A strategy's
   size is rounded down, a buy's limit down, a sale's limit up, and a stop price to the nearest
   step. An order by hand was rounded before the screen showed it, and is refused if it no longer
   fits.
7. **A price.** The host asked for the bid and the ask at most 10 seconds ago, the answer names the
   market, and the bid is below the ask.
8. **Near the market.** This depends on the order:
   - With a limit and no stop price: a buy's limit is at most 2 % above the ask, a sale's at most 2
     % below the bid. In the other direction there is no bound.
   - With a stop price: the market hasn't reached it yet. The order also has a limit, at most 5 %
     from the stop price unless the user changes that. Without one it would fill at any price.
   - With neither: the bid and the ask are at most 2 % apart.
9. **Within the maximums.** The order's value, at the highest of its limit, its stop price and the
   market, is within the **order maximum**. A strategy's opening orders since it was armed are
   together within the **arming maximum**, and there are at most 20 an hour, the **hourly order
   count**, unless the user changes that. Both maximums are in the market's quote currency and shown
   with its name. Neither starts out as unlimited.

| Check | Opening, strategy | Opening, by hand | Closing, strategy | Closing, by hand | The host's own |
|-------|:---:|:---:|:---:|:---:|:---:|
| 1. Fresh | yes | yes | yes | yes | no |
| 2. Armed | yes | – | yes | – | no |
| 3. Unlocked | yes | yes | no | yes | no |
| 4. Not sent before | yes | yes | yes | yes | no |
| 5. Its market | yes | yes | yes | yes | yes |
| 6. Its steps | yes | yes | yes | yes | yes |
| 7. A price | yes | yes | no | no | no |
| 8. Near the market | yes | yes | no | no | no |
| 9. Within the maximums | yes | order maximum only | no | no | no |

A stop that passed its gate before Cancel all was pressed, before the app locked, or before its
strategy was disarmed, still goes out, whether a strategy or the user placed it: checks 1, 2 and 3
don't hold it up. Otherwise a stop that was just being moved, or that takes the place of a target,
would be lost and the position left without one.

The host's own orders are a stop or a target it makes, an order it places again, and a close because
the price is past the stop. An order that was set aside, or whose replacement was refused, is placed
again under its name with a new client id, whoever placed it first. That is why check 4 doesn't
cover this column.

A replacement has to pass the checks of the order it places. Of its value, what it adds to the old
order's counts towards the arming maximum.

**The size of a closing order** is cut down to what the account holds, less what orders that stay
resting claim. The host reads the balance again after each order and fill, and once more before it
refuses a sale because nothing is left.

**How much a strategy may sell** has a second bound: what it bought through this broker node, less
what it sold, less its closing orders that rest or whose outcome is unknown. A stop and a target of
one order count once. The host counts this in its own record, across armings and restarts, and the
arming screen shows it. If the strategy's resting closing orders would sell more than it has left,
the host makes them smaller or cancels them. So a strategy can never sell more coins than it bought.
If the user sold some by hand meanwhile, those may be coins the user held before.

**Market orders.** An opening order with neither limit nor stop price goes out as a limit order 2 %
past the ask, or the bid for a sale, that ends at once, so a thin market can't fill it at any price.
The screen says "Market, at most" with the price, or "at least". A closing one goes out as the
exchange's own market order, since getting out matters more than the price. The screen says that
too, and says when the host has no price to show.

### Stops

ADR 0105 says what the stop of an order does. A live broker adds:

- Where the exchange can hold the stop together with the order, the host places it there, and it
  works without the app.
- A target is placed beside the stop only where the exchange can hold both for the same coins.
  Otherwise the host keeps it, as ADR 0105 says, so it needs the app to run, and the screen says
  that.
- The stop was confirmed or armed with its order, so it goes out while the app is locked, however
  long after.
- Before it changes a stop to close a position, and before it replaces an order, the host saves what
  it is about to do. After a restart it reads both orders and finishes.
- It replaces an order in the exchange's own way where there is one, as Kraken has. Otherwise it
  cancels, reads what filled, and places the rest. For a stop it places the new one first, or, if
  the exchange holds the coins for the old one, cancels first and places a stop at the old price
  again if the new one is refused. The screen says when a position has no stop meanwhile.

**A sale while a stop rests.** Where the exchange holds the coins for the stop, a closing order that
ends at once needs some of them back. ADR 0105 sets the stop aside for that. With real money the
stop is only made smaller, by no more than the sale needs.

The host works out in one place for each market what every stop **should cover**, and corrects what
the exchange shows until the two agree, both rounded down to the market's step. It keeps this size
in the account's record, whatever the exchange shows. The size starts as the one the stop was placed
with. For a stop placed together with its order, it starts at nothing, since what the order buys is
added. Then:

- What the stop's own order buys is added.
- What the stop, its target or the host's close in its place sold comes off, each coin once.
- What it gave way to a sale comes off: the part that filled, counting coins that nothing claimed
  first. Until the sale's 5 seconds are over, the part that may still fill comes off too. A coin
  that counts in the line above doesn't count here again.
- If the stop is replaced, the difference between the new size and the one it was listed with is
  added or taken off. So a stop that is only moved while it is small still grows back. If its time
  was already over, as ADR 0105 allows, the size it had before that counts. If an order that isn't a
  stop takes its place, it should cover nothing.
- It should cover nothing once its time is over, once the position has reached zero or changed side,
  or once anyone but the host has cancelled it.

Together the resting closing orders never claim more than is held. If less is held than they should
cover, the host asks for no more than that, and leaves the size in the record as it is. Only when it
has read the orders and then the balance again, and no fill explains the difference, did coins leave
in another way, such as a sale on the exchange's own site. Then it cuts the sizes in the order ADR
0105 gives, and what is cut doesn't come back.

So coins that had no stop never get one by a sale. A sale then goes like this:

1. **Before anything changes,** the host makes the sale's checks and saves what it is about to do.
   After that the checks 1 to 3 don't hold the sale up.
2. **The resting orders give way.** Coins that nothing claims go first. Then the resting orders give
   way in the order ADR 0105 gives for cutting claims, until the sale fits. A strategy's sale never
   touches an order placed by hand, and is cut to what is left.
3. **The stop gets smaller.** The host uses the exchange's own call to change an order where there
   is one, so there is no moment without a stop. Otherwise it cancels the stop, reads what the stop
   had sold by then unless the answer says so, and places the smaller one as the very next request
   for that key. If nothing stays to protect, it only cancels.
4. **The sale goes out** once that is confirmed, and at the latest 5 seconds after step 3 began,
   since getting out matters more.
5. **The stop grows back** to what it should cover once the exchange says that the sale has ended or
   was refused, or at once if the sale isn't sent after all, as after Cancel all. If the sale hasn't
   ended 5 seconds after it went out, the stop grows back all the same, and the host fits it again
   to what the sale still sells. A target that ended with its stop comes back with it, and every
   other order that gave way is placed again for what stays unsold, as ADR 0105 says.

If what stays is below the market's smallest order, it can't have a stop. The host then cancels the
stop, says once that the rest is too small for one, and doesn't try again until what the stop should
cover is large enough. Opening orders go on.

While a sale by hand hasn't ended and its 5 seconds aren't over, another one waits, and no stop
grows. The time it waits doesn't count for check 1. After that the next one can start, and the
screen says that the first may still fill. On a market with shorts all of this holds for a buy that
closes one.

**When an outcome is known.** Each of these requests is given up after 5 seconds, and carries that
as its deadline where the exchange can drop a late one. For a new order the rules [below](#sending)
hold. The outcome of a change or a cancel is known only once the exchange shows its effect, or once
its deadline has passed and the order is as it was. A request without a deadline, as a cancel is at
Kraken, counts as over once the exchange can no longer take it, such as after it accepted a later
nonce of the same key; the `Exchange` says whether that holds. A cancel may be sent again at any
time, since a second one does no harm. A sale has ended only when the exchange says so, and not
while it rests or fills. Until all of that is known, the host goes on comparing, whatever became of
the sale. It takes the balance and the orders from the private feed, and while that is down it reads
them every 10 seconds.

**If a stop can't be placed or made larger,** the host tries again at once, after 1, 2, 5 and 10
seconds, and then every 10 seconds, or when the exchange allows the next request. It sends another
request for a stop only once the outcome of the one before is known, so there are never two. Until
the exchange has confirmed the stop:

- The broker sends no opening orders.
- The position doesn't look protected. `open_orders` doesn't list a stop that isn't confirmed, not
  even as `kept`. One that is confirmed and too small is listed with its real size. The host says in
  every window how much has no stop that should have one.
- That message offers to move the stop, to remove it, with the question about a stop, and to close
  the position. The host goes on with the new price, and stops trying once the user removed the
  stop.
- The host watches the price, and closes at the market once it reaches the stop, as it does when the
  price is already past it. This **close of its own** sells at most the part that should have a stop
  and has none, and for a strategy's stop at most what the strategy has left to sell. First the host
  cancels every stop whose outcome is unknown, by its client id, and waits at most 5 seconds for
  that. A sale whose outcome is unknown counts as filled when the host sizes the close. There is
  never a second close for the same coins before the outcome of the first is known.

Every stop and close carries the exchange's mark for an order that can only close, where there is
one.

**If the app ends in between,** the host reads the orders and the balance at the next start and
works out what each stop should cover. It tries once to place or enlarge what is missing, also while
the app is locked. Whatever comes of that, it then cancels the opening orders a strategy left and
goes on as usual, with the retries beside it. It never sends the sale again.

If the user quits the app, it first waits until each stop is as it should be and each sale has
ended. After 10 seconds it says what isn't, such as how much has no stop or which sale is still
unknown, and asks whether to quit all the same. It goes on trying while it asks.

### Sending

**How long an order lives.** The host works out the exchange's expiry from `until`. An order for one
bar expires when the bar after it ends. The host refuses a lifetime the exchange can't hold, and
tells the exchange to drop a request that arrives late, where it can.

**One at a time.** The host sends one signed request at a time for each key, so its nonces arrive in
order. Each nonce is higher than the last. Nonces, deadlines and expiry times follow the exchange's
time, so a wrong clock on the computer blocks nothing. Requests go in this order:

1. the user's cancels and closing orders, and stops and targets the host makes;
2. a strategy's cancels and closing orders;
3. opening orders;
4. reads for the lists.

A replacement goes with the kind of order it places, and a read that an order needs has that order's
place. A read is given up after 3 seconds, and at once if something with an earlier place waits.

A strategy's cancels and replacements are at most 120 an hour, the **hourly change count**, unless
the user changes that. Kraken counts them for each market and could otherwise refuse the user's.
When it is used up, the strategy's closing orders still go out. They aren't counted, but after 120
in an hour they go out at most one every 5 seconds, and the time one waits for this doesn't count
for check 1.

**The record.** Before an order goes out, the host writes its name, a random client id with a mark
of this installation, and what it will send to the account's record on disk, and waits until it is
there. The record holds no key. One running app on a computer holds the key's lock, and the setup
screen advises a key that nothing else uses. The host sends no opening orders while the record can't
be read or written, or while the exchange shows an order with this installation's mark that the
record doesn't have. It goes on once the user has looked at the resting orders. Cancels and closing
orders still go out.

**Nothing is sent twice.** Kraken takes a client id a second time once the first order has ended, so
sending again could buy twice. An answer counts as placed or refused only if the `Exchange` can tell
for certain. An outcome is **unknown** after no answer in time, a redirect, a server error, or a
body or a reason the `Exchange` can't be sure of, such as Kraken's `Deadline elapsed`. While one is
unknown, the broker sends no opening orders, and goes on cancelling and closing. If it is a stop's,
the host says that the position may be unprotected. The outcome becomes known in one of three ways
(#1013):

1. The host finds the client id among the resting or the ended orders.
2. The time after which the exchange drops the request has passed, and the exchange, asked after
   that, has the id in neither. Then the order doesn't exist.
3. The exchange stays out of reach, and the user looks there and says what became of the order.

Each order is settled by itself. The end of a live broker's start settles none ([ADR
0105](0105-orders-placed-by-hand.md#the-end-of-a-start)): it says only what rests by the exchange's
own list, and a request can still be on its way while the exchange makes that. So the start ends,
and an order whose outcome is unknown stays so. If the broker cancelled it by its client id and the
exchange confirmed that, it is settled too.

### Arming, locking and stopping

Arming shows the account, the market, the strategy's plugin, the sources that feed it, both
maximums, both hourly counts and how much the strategy may sell. An armed strategy's orders have no
screen of their own.

| What happens | A strategy's opening orders | A strategy's closing orders | Orders by hand |
|--------------|------|------|------|
| Arming ends: the user disarms, `orders` resets, or the strategy stops | cancelled | stay | stay |
| The app locks; arming goes on | cancelled, and no new ones | stay, and new ones go out | stay |
| The app quits | cancelled before it ends | stay | stay |
| The app crashed | cancelled at the next start, after one try to place each missing stop | stay | stay |
| Cancel all, which disarms every strategy | cancelled | cancelled except stops | cancelled except stops |
| Cancel all while the app is locked | cancelled | stay | opening ones cancelled |

#217 asked for every order to be cancelled when arming ends. Taking away a stop would leave the
position without protection, so closing orders stay. After disarming and after Cancel all, the host
shows each position that has no stop, offers to close it unless the app is locked, and says what it
couldn't cancel.

### Cancelling and the lock

A cancel needs no price. The host finds the client id in its record, or the id the exchange showed
for an order it didn't place.
[ADR 0105](0105-orders-placed-by-hand.md#cancelling-changing-and-closing) says what the user can
cancel, and what **Cancel all** and **Stops too** take.

**What a cancel can send.** The `Exchange` marks its cancel endpoints and the fields that hold the
exchange's order id and the client id. Besides what signing needs, a cancel holds only those, and an
id has to be one order's own. So the host never uses an exchange's way to cancel everything, a group
or a tag, or a timer that cancels later.

**When a cancel ends two orders.** A stop attached to an order of which nothing has filled protects
nothing yet, so it goes with that order, without a question. If cancelling an order would end any
other stop, the host treats both as chosen and asks first. This is so for a target that the exchange
links with a stop, and if the host can't tell whether two orders are linked, it treats them as
linked. Cancel all without Stops too keeps such an order, and the result names it with the reason.
So no stop is ever lost through its target. While the app is locked, such an order can't be
cancelled at all.

A stop that ended only because its order was cancelled doesn't count as cancelled by the user, so a
part that filled meanwhile gets its stop.

**When it is done.** An order counts as cancelled once the exchange says that it has ended. Until
then the host lists it as one that may still be there. Cancel all also takes orders whose outcome is
unknown, a stop only if the user confirmed it under Stops too. The host knows from its record which
are stops. It cancels the order by client id, and again when it shows up, until the outcome is
known. A Cancel all that isn't finished is in the account's record and goes on after a restart,
whatever the table above says.

After it cancelled a partly filled order, the host checks that the part that filled has its stop. It
places the stop if it is missing, unless the order had none or the user cancelled it.

**Whose orders.** Cancel all goes through every live account that is set up. On each it takes every
order in the account's market that isn't a stop, also those of other programs. It says how many
orders the key has resting in other markets.

**While the app is locked,** the only thing the user can start that reaches the exchange is a cancel
of opening orders: of one, or of all with Cancel all. Such a cancel can't spend money, open a
position or take away its protection. A strategy and the host go on cancelling as if the app weren't
locked. For the user's cancels these rules hold then:

- **Nothing takes protection away.** Only opening orders can be cancelled, one by one or with Cancel
  all. Stops, targets and every other closing order stay, and so does an order the host can't tell
  from one. Their cancel control and Stops too aren't offered until the app is unlocked. Cancel all
  names what it left and says that the app is locked.
- **Only a cancel.** A replacement, a moved line and a close need the app unlocked.
- **Only on the host's own controls,** by a press or a key. A panel's request is refused, and
  commands, the palette's plans and the developer channel can't cancel.
- **Nothing else opens.** What the host shows then is the orders and positions of the accounts whose
  orders are cancelled. They lead to no setting, trading key, limit or arming, and don't unlock the
  app.
- **The lock counts at the press.** When the app locks, an open question or order screen closes, and
  the result loses Stops too and its offer to close a position. A cancel that was pressed before
  that goes on.
- **Cancel all still disarms every strategy.** Disarming sends nothing to the exchange. Opening
  orders that are on their way or unknown are taken as when the app is unlocked.
- **The host reports it afterwards.** Once the app is unlocked, it lists what the user cancelled
  while it was locked and each position without a stop, until the user dismisses the list. The list
  is in the account's record, so a restart doesn't lose it.

## Consequences

At an exchange the app knows, no plugin ever handles a trading key, a signed request or its answer.
A hostile strategy can lose money only by trading: in the market it was armed for, within the arming
maximum, at prices near the market when it buys, and by selling what it bought at a bad moment. A
hostile ticket can bring up a screen, and cancel an order that isn't a stop for each press or key in
it. A plugin with prices can lie to a strategy, but the host checks orders against the prices it
reads itself.

The host now holds code that trades, for each exchange, and a mistake in it is as bad as a hostile
plugin was. That code is small, handles no text of a plugin's, and is tested against canned answers.
No test calls an exchange, and the user places the first real order.

Adding an exchange to trade on takes a release of the app, as it already did, since each needs its
code there. No plugin can add one. Every copy of the app holds the code of every exchange, also for
a user who has switched it off. A broker plugin fills orders on paper only, and can't reach the
network.

Anyone at a locked computer can see the accounts' orders and positions, cancel the opening orders,
and disarm the strategies. They can't take away a stop or a target, place or change an order, close
a position, or get at a key. But an armed strategy may answer a cancel with a closing order of its
own, and a strategy that was disarmed no longer closes anything. That is the price of cancelling in
a hurry without unlocking the app first.

A stop without a limit, and a market order that closes, can fill at a bad price in a fast market.
The other choice is to stay in the position.

An exchange that lies about its prices, balances or orders deceives the host, and so does another
program of the user's that can change the app's files. The system's store protects the limits as far
as it protects the key (#988).

If the app isn't running, a strategy does nothing, and a stop the exchange doesn't hold isn't there.

A plugin that signs its requests to get data can't do so any more. No plugin does that today.

The secrets calls lose the Sign use while `ABI_VERSION` 11 still gathers changes, so #990 goes in
without it. Of ADR 0104's three kinds only the token is left, so the manifest, the grants file, the
saved key and a plugin's entry hold no kind. An exchange's key is saved with its exchange and with
whether it is sent or signs.

## What came of the proposal

This page is complete without #1011, which proposed 15 rules. Those about reading a request (1, 6,
7, 8 and 13) are gone, because the host writes it. The others are kept, with four differences:

- A closing order is cut down to what may be sold, where rule 11 refused it.
- A cancel is the host's own (12).
- An order goes out within 10 seconds of the press, not a minute (14).
- While the app is locked, the user can cancel opening orders and a strategy can still close (15),
  since a lock mustn't keep the user from stopping an order that spends money, or a strategy from
  closing a position.
