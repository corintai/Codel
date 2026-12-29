def load_model(data):
    import xgboost
    model = xgboost.Booster(params={"nthread": 1})
    model.load_model(bytearray(data))
    count = model.num_features()
    predict = model.inplace_predict
    return count, predict
