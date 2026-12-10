# One port per scenario

A run can play several scenarios at once, each against its own client. Each scenario listens on its own address, and a client is matched to a scenario by the port it connects to. We rejected the alternatives: assigning scenarios in accept order makes tests flaky when clients connect concurrently, and routing by the first message fails when sparring speaks first or when two scenarios open the same way. Routing by session identity (e.g. FIX CompIDs on one shared port) may come later as an opt-in once protocol codecs exist; it does not replace this default.
