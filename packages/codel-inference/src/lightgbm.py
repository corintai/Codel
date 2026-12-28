def load_model(data):
    import lightgbm
    model = lightgbm.Booster(model_str=data.decode())
    count = model.num_feature()
    predict = lambda x: model.predict(x, num_threads=1)
    return count, predict
