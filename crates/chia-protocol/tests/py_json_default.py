def test_missing_fields(record_type: type) -> None:
    record = record_type.from_json_dict({"required": 42})
    assert record.to_json_dict() == {"required": 42, "version": 0, "extra": None}

    record = record_type.from_json_dict({"required": 42, "extra": 7})
    assert record.to_json_dict() == {"required": 42, "version": 0, "extra": 7}
