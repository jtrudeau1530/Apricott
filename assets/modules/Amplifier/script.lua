function process(inputs, outputs, params, frame_count)
    local gain = params[1] or 1.0
    for ch = 1, #inputs do
        local inp = inputs[ch]
        local out = outputs[ch]
        for i = 1, frame_count do
            out[i] = inp[i] * gain
        end
    end
end
