function process(inputs, outputs, params, frame_count)
    -- Silence outputs first
    for ch = 1, #outputs do
        for i = 1, frame_count do
            outputs[ch][i] = 0.0
        end
    end

    -- Mix all inputs into outputs
    local input_count = #inputs
    if input_count == 0 then return end

    for ch = 1, #inputs do
        local out_ch = ((ch - 1) % #outputs) + 1
        local inp = inputs[ch]
        local out = outputs[out_ch]
        for i = 1, frame_count do
            out[i] = out[i] + inp[i]
        end
    end
end
