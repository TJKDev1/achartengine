- **host, abi, desktop:** the host keeps the orders that a strategy sent to a paper broker and that
  the broker hasn't answered: `NodeLink::unanswered_orders` lists them, each with its size and
  prices, and says which are unknown since the broker started over. A broker that is built again as it
  was takes them over (`HostServices::with_unanswered_orders`). `achart_abi::orders::asks_for_order`
  says which rows get an answer (#1173).
- **docs:** ADR 0105 says what a paper broker that keeps an account has to do when it starts over
  (#1173). It waits with its first `open_orders` until every row it took before is saved or refused,
  and sends no `positions` before that. It fills nothing until the update after. `fills` and
  `hand_fills` then each have at least the latest 256 orders that ended before the start. In every
  update it takes in the cancels by hand of orders it has before the price. It never places a second
  order under a name it has taken, and refuses the row if that order has ended and no output shows
  it.
