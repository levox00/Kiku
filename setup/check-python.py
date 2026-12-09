import sys,struct
if sys.argv[1]=='base':
    assert sys.version_info[:2]==(3,12) and struct.calcsize('P')==8, 'Python 3.12 x64 required'
else:
    import torch
    assert torch.cuda.is_available(), 'CUDA unavailable; check NVIDIA driver'
    assert torch.cuda.is_bf16_supported(), 'GPU needs bfloat16 support'
    # Test a CUDA allocation/kernel, not just device enumeration.
    assert (torch.ones(1,device='cuda',dtype=torch.bfloat16)+1).item()==2
    if sys.argv[1]!='probe':
        print(torch.__version__, torch.cuda.get_device_name(0))
        print('VRAM GiB:', round(torch.cuda.get_device_properties(0).total_memory/2**30,1))
    if sys.argv[1]=='haru':
        import sphn
        from haru.audio import prepare_reference,load_audio,save_audio
        from haru.server import build_parser
        build_parser().parse_args(['--model','test','--device','cuda','--host','127.0.0.1','--port','8998','--codec-backend','torch'])
