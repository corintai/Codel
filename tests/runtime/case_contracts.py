"""Logical contracts shared by the case review integration tests."""

STORE = {
    "description": "Review attempts and latest severity by case",
    "key_types": ["STRING"],
    "value_types": ["INTEGER", "STRING"],
}
CONTRACTS = {
    "case_state": STORE,
    "QUEUE_REVIEW": {"description": "Queue a review", "params": {}},
    "NOTIFY_SUPERVISOR": {"description": "Notify the supervisor", "params": {}},
}
