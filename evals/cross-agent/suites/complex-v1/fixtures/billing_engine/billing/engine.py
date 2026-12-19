"""Billing event engine. See SPEC.md."""


def apply_events(events):
    charges = {}
    payments = {}
    ignored = []
    for event in events:
        kind = event.get("type")
        ident = event.get("id")
        if kind == "charge":
            amount = event.get("amount")
            if not isinstance(amount, int) or amount <= 0:
                raise ValueError("invalid amount")
            charges[ident] = {"amount": amount, "refunded": 0}
        elif kind == "payment":
            amount = event.get("amount")
            if not isinstance(amount, int) or amount <= 0:
                raise ValueError("invalid amount")
            payments[ident] = amount
        elif kind == "refund":
            charge_id = event.get("charge_id")
            amount = event.get("amount")
            if not isinstance(amount, int) or amount <= 0:
                raise ValueError("invalid amount")
            charge = charges.get(charge_id)
            if charge is None:
                raise ValueError("unknown charge")
            charge["refunded"] += amount
        else:
            raise ValueError("unknown event type")
    total_refunded = sum(c["refunded"] for c in charges.values())
    return {
        "charges": charges,
        "payments": payments,
        "balance": sum(c["amount"] for c in charges.values())
        - sum(payments.values())
        - total_refunded,
        "ignored": ignored,
    }
