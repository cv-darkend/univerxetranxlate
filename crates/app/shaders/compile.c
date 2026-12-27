/* Compiles one HLSL entry point with D3DCompileFromFile, like `fxc /O3 /Fo`.
 * Built and run under Wine by regenerate.sh. */
#define COBJMACROS
#include <stdio.h>
#include <windows.h>
#include <d3dcompiler.h>

int main(int argc, char **argv)
{
    WCHAR source[MAX_PATH];
    ID3DBlob *code = NULL, *errors = NULL;
    HRESULT result;
    FILE *output;
    size_t size, written;

    if (argc != 5) {
        fprintf(stderr, "usage: compile SOURCE ENTRY_POINT PROFILE OUTPUT\n");
        return 2;
    }
    if (!MultiByteToWideChar(CP_ACP, 0, argv[1], -1, source, MAX_PATH)) {
        fprintf(stderr, "bad source path\n");
        return 1;
    }
    result = D3DCompileFromFile(source, NULL, D3D_COMPILE_STANDARD_FILE_INCLUDE, argv[2], argv[3],
                                D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &code, &errors);
    if (errors)
        fprintf(stderr, "%s\n", (const char *)ID3D10Blob_GetBufferPointer(errors));
    if (FAILED(result)) {
        fprintf(stderr, "%s: D3DCompileFromFile failed: 0x%08lx\n", argv[2], (unsigned long)result);
        return 1;
    }
    output = fopen(argv[4], "wb");
    if (!output) {
        perror(argv[4]);
        return 1;
    }
    size = ID3D10Blob_GetBufferSize(code);
    written = fwrite(ID3D10Blob_GetBufferPointer(code), 1, size, output);
    if (fclose(output) != 0 || written != size) {
        fprintf(stderr, "%s: write failed\n", argv[4]);
        return 1;
    }
    return 0;
}
