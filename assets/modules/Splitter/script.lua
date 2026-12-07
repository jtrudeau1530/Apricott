function process(inputs, outputs, params, frame_count)
    -- Copy input to all outputs (signal split)
    for ch = 1, #outputs do
        local in_ch = ((ch - 1) % #inputs) + 1
        local inp = inputs[in_ch]
        local out = outputs[ch]
        for i = 1, frame_count do
            out[i] = inp[i]
        end
    end
end
