import unittest

from inventory import orders, reservations
from inventory.validation import validate_price, validate_qty, validate_sku


class ValidationTests(unittest.TestCase):
    def test_valid_values(self):
        validate_sku("AB-1234")
        validate_qty(1)
        validate_qty(999)
        validate_price(0)
        validate_price(250)

    def test_invalid_sku(self):
        for bad in ["ab-1234", "AB-123", "AB-12345", "AB1234", 7, None]:
            with self.assertRaisesRegex(ValueError, "invalid sku"):
                validate_sku(bad)

    def test_invalid_qty(self):
        for bad in [0, 1000, -1, 1.5, "2", None, True, False]:
            with self.assertRaisesRegex(ValueError, "invalid quantity"):
                validate_qty(bad)

    def test_invalid_price(self):
        for bad in [-1, 1.5, "100", None, True, False]:
            with self.assertRaisesRegex(ValueError, "invalid price"):
                validate_price(bad)


class InventoryTests(unittest.TestCase):
    def test_reserve_ok(self):
        stock = {"AB-1234": 10}
        result = reservations.reserve(stock, "AB-1234", 3)
        self.assertEqual(result, {"AB-1234": 7})
        self.assertEqual(stock, {"AB-1234": 10})

    def test_reserve_insufficient(self):
        stock = {"AB-1234": 1}
        with self.assertRaisesRegex(ValueError, "insufficient stock for AB-1234: have 1, need 2"):
            reservations.reserve(stock, "AB-1234", 2)
        self.assertEqual(stock, {"AB-1234": 1})

    def test_place_order_ok(self):
        stock = {"AB-1234": 10, "CD-0001": 5}
        lines = [
            {"sku": "AB-1234", "qty": 2, "price_cents": 100},
            {"sku": "CD-0001", "qty": 1, "price_cents": 250},
        ]
        result, total = orders.place_order(stock, lines)
        self.assertEqual(result, {"AB-1234": 8, "CD-0001": 4})
        self.assertEqual(total, 450)
        self.assertEqual(stock, {"AB-1234": 10, "CD-0001": 5})

    def test_place_order_rejects_bool_qty(self):
        stock = {"AB-1234": 5}
        with self.assertRaisesRegex(ValueError, "invalid quantity"):
            orders.place_order(stock, [{"sku": "AB-1234", "qty": True, "price_cents": 10}])

    def test_place_order_atomic_on_error(self):
        stock = {"AB-1234": 5}
        lines = [
            {"sku": "AB-1234", "qty": 2, "price_cents": 10},
            {"sku": "AB-1234", "qty": 4, "price_cents": 10},
        ]
        with self.assertRaises(ValueError):
            orders.place_order(stock, lines)
        self.assertEqual(stock, {"AB-1234": 5})


if __name__ == "__main__":
    unittest.main()
