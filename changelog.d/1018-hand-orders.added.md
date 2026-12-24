- **desktop:** an app can place, replace and cancel orders in the user's name at a broker on paper:
  `Host::connect_hand_orders` connects the host's node to the broker, `Host::order_by_hand` asks,
  `Host::withdraw_hand_order` takes back what still waits, `Host::hand_order_state` says what became
  of it, and `Host::broker_ports` names the outputs with the broker's answers (#1018, ADR 0105).
- **host, abi:** the port tags `orders-by-hand` and `orders-by-hand-live`, with a gate of their own
  on a broker's input. The host drops both from every plugin's output, whatever it was granted
  (#1018).
- **core:** `Graph::will_start_over` says whether a node will lose what reaches it in the next step,
  and `Graph::input_is_optional` whether a node runs without an input (#1018).
